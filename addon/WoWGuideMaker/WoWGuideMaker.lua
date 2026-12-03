-- WoWGuideMaker
--
-- Records the character's state for re-planning a guide from where you actually are
-- (`wgm replan`), and a small event log for calibrating predictions later:
--   * a snapshot of the character, refreshed on /reload and logout: level, XP, rested XP,
--     position, completed quests, the quest log with objective progress, hearthstone,
--     known flight points;
--   * the hearthstone's position, recorded when you set it at an innkeeper;
--   * known flight points, recorded when you open a flight map;
--   * events with timestamps: quests accepted and turned in, level-ups.
--
-- The snapshot is refreshed every minute while playing and after turn-ins and level-ups.
-- Everything is written to SavedVariables on /reload or logout:
--   WTF/Account/<account>/SavedVariables/WoWGuideMaker.lua
-- `/wgm` opens the window; `/wgm status` prints what the next snapshot will hold.

local VERSION = 1
local HEARTHSTONE = 6948
local MAX_EVENTS = 5000

WoWGuideMakerDB = WoWGuideMakerDB or {}

-- "Realm/Name Surname", or just "Name Surname" where the client reports no realm (Forever
-- does). Forever's characters have surnames, and many share a first name: UnitName gives the
-- surname second (where retail gives the realm). Also the key from before surnames (the first
-- name alone), when it differs.
local function characterKey()
  local realm = GetRealmName()
  local name, surname = UnitName("player")
  local full = name
  if surname and surname ~= "" then
    full = name .. " " .. surname
  end
  local prefix = ""
  if realm and realm ~= "" then
    prefix = realm .. "/"
  end
  local old = nil
  if full ~= name then
    old = prefix .. name
  end
  return prefix .. full, old
end

local function character()
  local db = WoWGuideMakerDB
  db.version = VERSION
  db.characters = db.characters or {}
  local key, old = characterKey()
  -- An entry kept under the first name alone, from before surnames: this character's when
  -- its snapshot is of this race and class (another with the same first name may have made it).
  if old and not db.characters[key] and db.characters[old] then
    local taken = db.characters[old].snapshot
    if not taken or (taken.race == select(2, UnitRace("player"))
        and taken.class == select(2, UnitClass("player"))) then
      db.characters[key] = db.characters[old]
      db.characters[old] = nil
    end
  end
  local entry = db.characters[key] or {}
  db.characters[key] = entry
  entry.flights = entry.flights or {}
  entry.events = entry.events or {}
  return entry
end

-- The player's world position: instance (map id) and yards.
local function worldPosition()
  local uiMapID = C_Map.GetBestMapForUnit("player")
  if not uiMapID then
    return nil
  end
  local mapPos = C_Map.GetPlayerMapPosition(uiMapID, "player")
  if not mapPos then
    return nil
  end
  local ok, instance, pos = pcall(C_Map.GetWorldPosFromMapPos, uiMapID, mapPos)
  if ok and instance and pos then
    return { instance = instance, x = pos.x, y = pos.y }
  end
end

local function completedQuests()
  local ids = {}
  if C_QuestLog and C_QuestLog.GetAllCompletedQuestIDs then
    local ok, list = pcall(C_QuestLog.GetAllCompletedQuestIDs)
    if ok and list then
      for _, id in ipairs(list) do
        ids[#ids + 1] = id
      end
      return ids
    end
  end
  if GetQuestsCompleted then
    local done = {}
    GetQuestsCompleted(done)
    for id in pairs(done) do
      ids[#ids + 1] = id
    end
  end
  table.sort(ids)
  return ids
end

-- Objective progress of a quest in the log: text, type, fulfilled, required, finished.
local function objectives(questID, logIndex)
  local list = {}
  if C_QuestLog and C_QuestLog.GetQuestObjectives then
    local ok, objectives = pcall(C_QuestLog.GetQuestObjectives, questID)
    if ok and objectives then
      for _, objective in ipairs(objectives) do
        list[#list + 1] = {
          text = objective.text,
          type = objective.type,
          fulfilled = objective.numFulfilled,
          required = objective.numRequired,
          finished = objective.finished,
        }
      end
      return list
    end
  end
  -- Older API: "Plainstrider Meat: 3/7".
  if not (GetNumQuestLeaderBoards and GetQuestLogLeaderBoard) then
    return list
  end
  for index = 1, GetNumQuestLeaderBoards(logIndex) do
    local text, kind, finished = GetQuestLogLeaderBoard(index, logIndex)
    local fulfilled, required = (text or ""):match("(%d+)%s*/%s*(%d+)")
    list[#list + 1] = {
      text = text,
      type = kind,
      fulfilled = tonumber(fulfilled),
      required = tonumber(required),
      finished = finished,
    }
  end
  return list
end

-- One quest log entry: title, header or not, complete or not, quest id. The Forever client
-- has the newer C_QuestLog API; older clients have the globals (as in Questie's compat layer).
local function logEntry(index)
  if C_QuestLog and C_QuestLog.GetInfo then
    local info = C_QuestLog.GetInfo(index)
    if not info then
      return nil
    end
    local complete = not info.isHeader and C_QuestLog.IsComplete
      and C_QuestLog.IsComplete(info.questID)
    return info.title, info.isHeader, complete and 1 or nil, info.questID
  end
  local title, _, _, isHeader, _, isComplete, _, questID = GetQuestLogTitle(index)
  return title, isHeader, isComplete, questID
end

local function questLogSize()
  if C_QuestLog and C_QuestLog.GetNumQuestLogEntries then
    return C_QuestLog.GetNumQuestLogEntries()
  end
  return GetNumQuestLogEntries()
end

-- Seconds left on timed quests, by quest log index: the classic quest timer API.
local function questTimers()
  local timers = {}
  if GetQuestTimers and GetQuestIndexForTimer then
    local ok, list = pcall(function() return { GetQuestTimers() } end)
    if ok then
      for timer, seconds in ipairs(list) do
        local index = GetQuestIndexForTimer(timer)
        if index and tonumber(seconds) then
          timers[index] = tonumber(seconds)
        end
      end
    end
  end
  return timers
end

-- Seconds left on a timed quest: the newer API by quest id, else the classic timers.
local function timeLeft(questID, index, timers)
  if C_QuestLog and C_QuestLog.GetTimeAllowed then
    local ok, total, elapsed = pcall(C_QuestLog.GetTimeAllowed, questID)
    if ok and tonumber(total) and tonumber(elapsed) and total > 0 then
      return math.max(0, total - elapsed)
    end
  end
  return timers[index]
end

local function questLog()
  local log = {}
  local timers = questTimers()
  for index = 1, questLogSize() do
    local title, isHeader, isComplete, questID = logEntry(index)
    if not isHeader and questID and questID > 0 then
      log[#log + 1] = {
        id = questID,
        title = title,
        complete = isComplete == 1 or isComplete == true,
        objectives = objectives(questID, index),
        timeLeft = timeLeft(questID, index, timers),
      }
    end
  end
  return log
end

local function hearthCooldown()
  local getCooldown = (C_Container and C_Container.GetItemCooldown) or GetItemCooldown
  local start, duration = getCooldown(HEARTHSTONE)
  if start and start > 0 and duration and duration > 0 then
    return math.max(0, start + duration - GetTime())
  end
  return 0
end

-- /played: asked once a session, quietly, then counted on from there, so every event and
-- snapshot can carry it without asking the server again.
local playedTotal, playedAt
local askingPlayed = false

local function playedNow()
  if playedTotal and playedAt then
    return math.floor(playedTotal + GetTime() - playedAt)
  end
end

local function askPlayed()
  if askingPlayed or not RequestTimePlayed then
    return
  end
  askingPlayed = true
  RequestTimePlayed()
end

-- The chat frame prints the answer; not when the addon asked.
if ChatFrame_DisplayTimePlayed then
  local display = ChatFrame_DisplayTimePlayed
  ChatFrame_DisplayTimePlayed = function(...)
    if askingPlayed then
      return
    end
    return display(...)
  end
end

-- Each part is read on its own: a client API that differs or fails costs that part only, and
-- the error is kept in the snapshot so it can be fixed.
local function snapshot()
  local entry = character()
  local errors = {}
  local function safe(name, read)
    local ok, value = pcall(read)
    if ok then
      return value
    end
    errors[#errors + 1] = name .. ": " .. tostring(value)
  end
  local known = {}
  for id in pairs(entry.flights) do
    known[#known + 1] = id
  end
  table.sort(known)
  local taken = {
    version = VERSION,
    time = time(),
    build = safe("build", function()
      local version, build = GetBuildInfo()
      return version .. "." .. build
    end),
    race = safe("race", function() return select(2, UnitRace("player")) end),
    class = safe("class", function() return select(2, UnitClass("player")) end),
    faction = safe("faction", function() return UnitFactionGroup("player") end),
    level = safe("level", function() return UnitLevel("player") end),
    xp = safe("xp", function() return UnitXP("player") end),
    xpMax = safe("xpMax", function() return UnitXPMax("player") end),
    rested = safe("rested", function() return GetXPExhaustion() or 0 end),
    money = safe("money", GetMoney),
    position = safe("position", worldPosition),
    bind = safe("bind", GetBindLocation),
    bindPosition = entry.bindPosition,
    hearthCooldown = safe("hearthCooldown", hearthCooldown),
    played = playedNow(),
    completed = safe("completed", completedQuests),
    log = safe("log", questLog),
    flights = known,
    errors = errors,
  }
  -- At a real logout the client already reports XP 0, no completed quests and no position.
  -- Never save such a reading over a good snapshot.
  if taken.xpMax and taken.xpMax > 0 and taken.position then
    entry.snapshot = taken
  else
    taken.discarded = true
  end
  return taken
end

-- Refresh the snapshot, ignoring failures: it also runs from timers.
local function refresh()
  pcall(snapshot)
end

local function logEvent(kind, fields)
  local events = character().events
  local event = fields or {}
  event.t = time()
  event.e = kind
  event.level = UnitLevel("player")
  event.xp = UnitXP("player")
  event.played = playedNow()
  events[#events + 1] = event
  while #events > MAX_EVENTS do
    table.remove(events, 1)
  end
end

-- At a flight master: the nodes this character knows.
local function recordFlights()
  if not (GetTaxiMapID and C_TaxiMap and C_TaxiMap.GetAllTaxiNodes) then
    return
  end
  local ok, nodes = pcall(C_TaxiMap.GetAllTaxiNodes, GetTaxiMapID())
  if not ok or not nodes then
    return
  end
  local flights = character().flights
  for _, node in ipairs(nodes) do
    local reachable = Enum.FlightPathState and node.state ~= Enum.FlightPathState.Unreachable
    if node.nodeID and reachable then
      flights[node.nodeID] = true
    end
  end
end

local frame = CreateFrame("Frame")
frame:RegisterEvent("PLAYER_LOGOUT")
frame:RegisterEvent("TAXIMAP_OPENED")
frame:RegisterEvent("HEARTHSTONE_BOUND")
frame:RegisterEvent("QUEST_ACCEPTED")
frame:RegisterEvent("QUEST_TURNED_IN")
frame:RegisterEvent("PLAYER_LEVEL_UP")
frame:RegisterEvent("PLAYER_ENTERING_WORLD")
frame:RegisterEvent("TIME_PLAYED_MSG")
frame:SetScript("OnEvent", function(_, event, ...)
  -- Never let a client API difference break the game's own handling of these events.
  local ok, err = pcall(function(...)
    if event == "PLAYER_LOGOUT" then
      snapshot()
    elseif event == "PLAYER_ENTERING_WORLD" then
      -- Keep the snapshot fresh while playing, not only at /reload: a minute at most old.
      if C_Timer then
        C_Timer.After(2, askPlayed)
        C_Timer.After(5, refresh)
        if not WoWGuideMakerTicker and C_Timer.NewTicker then
          WoWGuideMakerTicker = C_Timer.NewTicker(60, refresh)
        end
      end
    elseif event == "TIME_PLAYED_MSG" then
      local total = ...
      playedTotal, playedAt = total, GetTime()
      -- The chat frame handles the same event: stay quiet until it has.
      if askingPlayed and C_Timer then
        C_Timer.After(0, function()
          askingPlayed = false
        end)
      else
        askingPlayed = false
      end
    elseif event == "TAXIMAP_OPENED" then
      recordFlights()
    elseif event == "HEARTHSTONE_BOUND" then
      local entry = character()
      entry.bindPosition = worldPosition()
      logEvent("bind", { place = GetBindLocation() })
    elseif event == "QUEST_ACCEPTED" then
      local first, second = ...
      -- Classic passes (logIndex, questID); newer clients pass (questID).
      logEvent("accept", { quest = second or first })
    elseif event == "QUEST_TURNED_IN" then
      local questID, xp = ...
      logEvent("turnin", { quest = questID, gained = xp })
      if C_Timer then
        C_Timer.After(1, refresh)
      end
    elseif event == "PLAYER_LEVEL_UP" then
      local level = ...
      logEvent("level", { reached = level })
      if C_Timer then
        C_Timer.After(1, refresh)
      end
    end
  end, ...)
  if not ok then
    print("WoWGuideMaker: " .. tostring(err))
  end
end)

-- Strings to copy and paste, so nothing needs files: the character for the web app, and
-- guides from the web app. Both are base64 of Deflate-compressed data (C_EncodingUtil).
local SNAPSHOT_PREFIX = "WGM1S:"
local GUIDE_PREFIX = "WGM1G:"
local EXPORT_EVENTS = 500

-- The addon's version from its .toc: "1" from a copy of the repository, "1+dd3f8d07" from a
-- release (`wgm release` stamps in its content), for the web app to tell an older addon.
local function addonVersion()
  local get = (C_AddOns and C_AddOns.GetAddOnMetadata) or GetAddOnMetadata
  if not get then
    return nil
  end
  local ok, version = pcall(get, "WoWGuideMaker", "Version")
  if ok then
    return version
  end
  return nil
end

-- The guide RestedXP has this character on and its step, from RestedXP's own saved data, so a
-- tester's character string says where they were when something looked wrong.
local function following()
  local data = _G.RXPCData
  if type(data) ~= "table" or not data.currentGuideName then
    return nil
  end
  return {
    guide = data.currentGuideName,
    group = data.currentGuideGroup,
    step = data.currentStep,
  }
end

local function canEncode()
  return C_EncodingUtil and C_EncodingUtil.SerializeCBOR and C_EncodingUtil.CompressString
    and C_EncodingUtil.EncodeBase64 and C_EncodingUtil.DecodeBase64
    and C_EncodingUtil.DecompressString and Enum and Enum.CompressionMethod
end

-- The character as a string: the snapshot and the recent event log.
local function snapshotString()
  local current = snapshot()
  local entry = character()
  local events = {}
  for index = math.max(1, #entry.events - EXPORT_EVENTS + 1), #entry.events do
    events[#events + 1] = entry.events[index]
  end
  local payload = {
    character = characterKey(),
    snapshot = entry.snapshot or current,
    events = events,
    addon = addonVersion(),
    following = following(),
  }
  local cbor = C_EncodingUtil.SerializeCBOR(payload)
  local compressed = C_EncodingUtil.CompressString(cbor, Enum.CompressionMethod.Deflate)
  return SNAPSHOT_PREFIX .. C_EncodingUtil.EncodeBase64(compressed)
end

local function decodeGuide(text)
  text = (text or ""):gsub("%s+", "")
  if text:sub(1, #GUIDE_PREFIX) ~= GUIDE_PREFIX then
    return nil, "that isn't a guide string from WoWGuideMaker"
  end
  local ok, data = pcall(C_EncodingUtil.DecodeBase64, text:sub(#GUIDE_PREFIX + 1))
  if not ok or not data then
    return nil, "the guide string is damaged; copy it again"
  end
  local unpacked, guide = pcall(C_EncodingUtil.DecompressString, data, Enum.CompressionMethod.Deflate)
  if not unpacked or not guide then
    return nil, "the guide string is damaged; copy it again"
  end
  return guide
end

-- Hand a guide to RestedXP through its public API, as guide addons do.
local function registerGuide(guide)
  if not (RXPGuides and RXPGuides.RegisterGuide) then
    return false, "RestedXP isn't loaded"
  end
  local ok, err = pcall(RXPGuides.RegisterGuide, guide)
  if not ok then
    return false, tostring(err)
  end
  return true
end

-- "Tauren Hunter 1-14 (from level 11) b9d50ff": the web app stamps its version into the
-- guides it makes; older ones named it only in a comment.
local function guideName(guide)
  local name = guide:match("#name ([^\n]+)") or "the guide"
  local build = guide:match("%-%- WoWGuideMaker web app (%S+)")
  if build and not name:find(build, 1, true) then
    name = name .. " (web app " .. build .. ")"
  end
  return name
end

-- A long guide comes in parts, each a RestedXP guide of its own named "<guide>, part 3/11
-- (14-17)". The parts of one guide share the name before ", part". (Guides from before set
-- lines, below.)
local function partOf(guide)
  local name = guide:match("#name ([^\n]+)") or ""
  local base, number, count = name:match("^(.-), part (%d+)/(%d+) %(")
  if base then
    return base, tonumber(number), tonumber(count)
  end
  return name, 1, 1
end

-- The guide maker writes a set line into every guide (export::SET_PREFIX): the guide's name
-- and tag, this part's label and every part's, in order, e.g.
-- "-- WoWGuideMaker set: Tauren Hunter 1-60 | b9d50ff | 18-24 | 1-12; 12-18; 18-24; ..."
-- A group that started apart labels its parts "alone 1-10" and "together 10-12".
local SET_PREFIX = "-- WoWGuideMaker set: "

local function split(text, separator)
  local fields = {}
  local start = 1
  while true do
    local at = text:find(separator, start, true)
    if not at then
      fields[#fields + 1] = text:sub(start)
      return fields
    end
    fields[#fields + 1] = text:sub(start, at - 1)
    start = at + #separator
  end
end

-- A guide's set line: { name, tag, label, labels }, or nil for a guide from before them.
local function setOf(guide)
  local at = guide:find(SET_PREFIX, 1, true)
  if not at then
    return nil
  end
  local fields = split(guide:sub(at + #SET_PREFIX):match("^[^\n]*"), " | ")
  if #fields < 4 then
    return nil
  end
  return { name = fields[1], tag = fields[2], label = fields[3], labels = split(fields[4], "; ") }
end

-- Which guide a part belongs to: its set, or before set lines its name before ", part".
local function setKey(guide)
  local set = setOf(guide)
  if set then
    return set.name .. " " .. set.tag, set
  end
  return (partOf(guide))
end

-- The imported guides, by name: the parts of the current guide (one, for a short guide).
-- Older saved variables kept a single guide.
local function storedGuides()
  if WoWGuideMakerDB.guide and not WoWGuideMakerDB.guides then
    local base = partOf(WoWGuideMakerDB.guide)
    WoWGuideMakerDB.guides = { [base] = WoWGuideMakerDB.guide }
    WoWGuideMakerDB.guideSet = base
  end
  WoWGuideMakerDB.guide = nil
  WoWGuideMakerDB.guides = WoWGuideMakerDB.guides or {}
  return WoWGuideMakerDB.guides
end

-- The current guide: its name and tag, and its parts ({ label, imported, next }, the first
-- not imported is next), with how many are imported. Guides from before set lines have no
-- parts listed, only the count their names give. Nil when none is imported.
local function currentGuide()
  local have, name, tag, count = {}, nil, nil, 0
  for _, guide in pairs(storedGuides()) do
    count = count + 1
    local set = setOf(guide)
    if set then
      have[set.label] = true
      name, tag = set.name, set.tag
    end
  end
  if count == 0 then
    return nil
  end
  local labels = WoWGuideMakerDB.guideParts
  if not name or not labels then
    local total = 1
    for _, guide in pairs(storedGuides()) do
      local _, _, of = partOf(guide)
      total = of
    end
    return { name = WoWGuideMakerDB.guideSet or "", tag = "", parts = {}, done = count, total = total }
  end
  local parts, done, found = {}, 0, false
  for index, label in ipairs(labels) do
    local imported = have[label] == true
    if imported then
      done = done + 1
    end
    parts[index] = { label = label, imported = imported, next = not imported and not found }
    found = found or not imported
  end
  return { name = name, tag = tag, parts = parts, done = done, total = #labels }
end

-- "28-33" or "alone 1-10": the head ("alone"), if any, and the levels.
local function chipText(label)
  local head, levels = label:match("^(%a+) (.+)$")
  return head, levels or label
end

local window

local WIDTH = 600
local PAD = 16
local CHIP_HEIGHT = 36
local GREEN = { 0.25, 1, 0.25 }
local RED = { 1, 0.25, 0.25 }
local GOLD = { 1, 0.82, 0 }
-- From this level a character has flight paths: with none recorded, the window says so.
local FLIGHTS_EXPECTED_LEVEL = 10

-- Hover text: a title and lines, read when shown (so it can change).
local function hoverText(frame, lines)
  frame.tip = lines
  frame:SetScript("OnEnter", function(self)
    GameTooltip:SetOwner(self, "ANCHOR_TOP")
    GameTooltip:SetText(self.tip[1])
    for index = 2, #self.tip do
      GameTooltip:AddLine(self.tip[index], 1, 1, 1, true)
    end
    GameTooltip:Show()
  end)
  frame:SetScript("OnLeave", function()
    GameTooltip:Hide()
  end)
end

local function playerName()
  local name, surname = UnitName("player")
  if surname and surname ~= "" then
    return name .. " " .. surname
  end
  return name or ""
end

local function renderCharacter()
  window.who:SetText(playerName())
  window.details:SetText(("Level %d %s, %s"):format(UnitLevel("player") or 0, UnitClass("player") or "",
    GetZoneText() or ""))
  local taken = character().snapshot
  local age = taken and taken.time and (time() - taken.time)
  if not age then
    window.age:SetText("")
  elseif age < 90 then
    window.age:SetText("just now")
  else
    window.age:SetText(("%d min ago"):format(math.floor(age / 60)))
  end
end

-- One part's chip, made the first time it's needed.
local function chip(index)
  local made = window.chips[index]
  if made then
    return made
  end
  local frame = CreateFrame("Frame", nil, window)
  frame.border = frame:CreateTexture(nil, "BACKGROUND")
  frame.border:SetAllPoints()
  frame.fill = frame:CreateTexture(nil, "BORDER")
  frame.fill:SetPoint("TOPLEFT", 1, -1)
  frame.fill:SetPoint("BOTTOMRIGHT", -1, 1)
  frame.fill:SetColorTexture(0.08, 0.07, 0.055)
  frame.head = frame:CreateFontString(nil, "OVERLAY", "GameFontDisableSmall")
  frame.head:SetPoint("TOP", 0, -4)
  frame.levels = frame:CreateFontString(nil, "OVERLAY", "GameFontHighlightSmall")
  frame.check = frame:CreateTexture(nil, "OVERLAY")
  frame.check:SetTexture("Interface\\Buttons\\UI-CheckBox-Check")
  frame.check:SetSize(14, 14)
  frame.check:SetPoint("TOPRIGHT", 3, 4)
  frame:EnableMouse(true)
  hoverText(frame, { "" })
  window.chips[index] = frame
  return frame
end

-- Remove every imported guide: RestedXP has no way to drop one it has loaded, so the game
-- reloads, and the guides are gone from its list (the player: "a button in the addon for
-- clearing all guides"). Its memory of your place in each stays in its own data.
local function clearGuides()
  wipe(storedGuides())
  WoWGuideMakerDB.guideSet = nil
  WoWGuideMakerDB.guideParts = nil
  ReloadUI()
end

StaticPopupDialogs["WOWGUIDEMAKER_CLEAR"] = {
  text = "Remove every WoWGuideMaker guide from RestedXP?\n\nThe game reloads to finish.",
  button1 = "Remove",
  button2 = CANCEL,
  OnAccept = clearGuides,
  timeout = 0,
  whileDead = true,
  hideOnEscape = true,
  preferredIndex = 3,
}

local function confirmClear()
  StaticPopup_Show("WOWGUIDEMAKER_CLEAR")
end

-- Lay the guide section out: its name, a chip per part (wrapping), the paste box and the
-- message; the window grows to fit.
local function renderGuide()
  local guide = currentGuide()
  window.clear:SetShown(guide ~= nil)
  if guide then
    window.guideName:SetText(guide.name)
    window.guideTag:SetText(guide.tag)
    window.guideCount:SetText(("%d of %d imported"):format(guide.done, guide.total))
  else
    window.guideName:SetText("None yet")
    window.guideTag:SetText("")
    window.guideCount:SetText("")
  end
  local parts = guide and guide.parts or {}
  local x, y = 0, -164
  local width = WIDTH - 2 * PAD
  for index, part in ipairs(parts) do
    local frame = chip(index)
    local head, levels = chipText(part.label)
    frame.head:SetText(head and head:upper() or "")
    frame.levels:ClearAllPoints()
    frame.levels:SetPoint(head and "BOTTOM" or "CENTER", 0, head and 5 or 0)
    frame.levels:SetText(levels)
    local chipWidth = math.max(34, math.ceil(math.max(frame.levels:GetStringWidth(),
      frame.head:GetStringWidth())) + 12)
    if x > 0 and x + chipWidth > width then
      x, y = 0, y - CHIP_HEIGHT - 4
    end
    frame:SetSize(chipWidth, CHIP_HEIGHT)
    frame:ClearAllPoints()
    frame:SetPoint("TOPLEFT", PAD + x, y)
    x = x + chipWidth + 4
    if part.imported then
      frame.border:SetColorTexture(0.18, 0.44, 0.18)
      frame.levels:SetTextColor(1, 1, 1)
    elseif part.next then
      frame.border:SetColorTexture(1, 0.82, 0)
      frame.levels:SetTextColor(1, 1, 1)
    else
      frame.border:SetColorTexture(0.23, 0.2, 0.17)
      frame.levels:SetTextColor(0.62, 0.62, 0.62)
    end
    frame.check:SetShown(part.imported)
    frame.tip = { ("Part %d: levels %s"):format(index, levels),
      part.imported and "Imported" or (part.next and "Next to import" or "Not imported yet") }
    frame:Show()
  end
  for index = #parts + 1, #window.chips do
    window.chips[index]:Hide()
  end
  if #parts > 0 then
    y = y - CHIP_HEIGHT - 10
  end
  window.paste:ClearAllPoints()
  window.paste:SetPoint("TOPLEFT", PAD + 6, y)
  y = y - 24 - 8
  local bottom = y
  if window.message:GetText() and window.message:GetText() ~= "" then
    window.message:ClearAllPoints()
    window.message:SetPoint("TOPLEFT", PAD, y)
    y = y - window.message:GetStringHeight() - 2
    window.under:ClearAllPoints()
    window.under:SetPoint("TOPLEFT", PAD, y)
    bottom = y - window.under:GetStringHeight()
  end
  window:SetHeight(-bottom + PAD)
end

-- A message under the paste box: what happened, and a line in grey under it.
local function say(color, text, under)
  window.message:SetText(text)
  window.message:SetTextColor(color[1], color[2], color[3])
  window.under:SetText(under or "")
  renderGuide()
end

-- Addons can't touch the clipboard on Forever (CopyToClipboard is blocked, and reading it was
-- never allowed), so the window does the rest: the character string is selected for Ctrl+C,
-- which closes the window, and a guide string pasted with Ctrl+V is imported at once.
local function copyCharacter()
  if not window.characterString then
    return
  end
  window.copy:SetFocus()
  window.copy:HighlightText()
  window.copying = true
  window.copyKey:Show()
end

-- "Imported part 5 of 14: levels 28-33", "Imported your guide alone: levels 1-10".
local function importedText(guide)
  local set = setOf(guide)
  if not set then
    return "Imported " .. guideName(guide)
  end
  local head, levels = chipText(set.label)
  if head == "alone" then
    return "Imported your guide alone: levels " .. levels
  elseif head == "together" then
    return "Imported the guide together: levels " .. levels
  end
  local index = 1
  for at, label in ipairs(set.labels) do
    if label == set.label then
      index = at
    end
  end
  if #set.labels == 1 then
    return "Imported the guide: levels " .. levels
  end
  return ("Imported part %d of %d: levels %s"):format(index, #set.labels, levels)
end

local function importGuide(text)
  local guide, problem = decodeGuide(text)
  window.paste:SetText("")
  if not guide then
    say(RED, problem, "Copy it again from the web app's Guide tab.")
    return
  end
  -- Edits to the box after a paste (a stray space) bring the same guide again: once is enough.
  if guide == window.imported then
    return
  end
  window.imported = guide
  -- The parts of one guide are kept together; a different guide replaces them.
  local key, set = setKey(guide)
  local guides = storedGuides()
  if WoWGuideMakerDB.guideSet ~= key then
    wipe(guides)
    WoWGuideMakerDB.guideSet = key
    WoWGuideMakerDB.guideParts = nil
  end
  -- Every part lists the parts; a character's guide alone lists its guides together too.
  if set and #set.labels > #(WoWGuideMakerDB.guideParts or {}) then
    WoWGuideMakerDB.guideParts = set.labels
  end
  guides[guide:match("#name ([^\n]+)") or key] = guide
  local ok, err = registerGuide(guide)
  if ok then
    say(GREEN, importedText(guide), "In RestedXP under WoWGuideMaker. /reload if it isn't listed yet.")
  else
    say(RED, "Saved " .. guideName(guide) .. ", but RestedXP said: " .. err, "It loads again on /reload.")
  end
end

local function readyToPaste()
  window.imported = nil
  window.copying = false
  window.copyKey:Hide()
  window.copy:HighlightText(0, 0)
  window.paste:SetText("")
  window.paste:SetFocus()
end

-- A one-line box for a long string: the whole string is in it, the start shows.
local function stringBox(width)
  local box = CreateFrame("EditBox", nil, window, "InputBoxTemplate")
  box:SetSize(width, 24)
  box:SetAutoFocus(false)
  box:SetMaxLetters(0)
  if box.SetMaxBytes then
    box:SetMaxBytes(0)
  end
  box:SetFontObject(ChatFontNormal)
  box:SetScript("OnEscapePressed", function()
    window:Hide()
  end)
  return box
end

local function label(text, y)
  local heading = window:CreateFontString(nil, "OVERLAY", "GameFontNormal")
  heading:SetPoint("TOPLEFT", PAD, y)
  heading:SetText(text)
  return heading
end

local function createWindow()
  window = CreateFrame("Frame", "WoWGuideMakerWindow", UIParent, "BasicFrameTemplateWithInset")
  window:SetSize(WIDTH, 300)
  window:SetPoint("CENTER")
  window:SetFrameStrata("DIALOG")
  window:SetMovable(true)
  window:EnableMouse(true)
  window:RegisterForDrag("LeftButton")
  window:SetScript("OnDragStart", window.StartMoving)
  window:SetScript("OnDragStop", window.StopMovingOrSizing)
  tinsert(UISpecialFrames, "WoWGuideMakerWindow")
  window.chips = {}

  local title = window:CreateFontString(nil, "OVERLAY", "GameFontHighlight")
  title:SetPoint("TOP", 0, -6)
  title:SetText("WoWGuideMaker")

  -- Your character: who, and the string to copy for the web app.
  label("Your character", -34)
  window.who = window:CreateFontString(nil, "OVERLAY", "GameFontHighlightLarge")
  window.who:SetPoint("TOPLEFT", PAD, -54)
  window.details = window:CreateFontString(nil, "OVERLAY", "GameFontDisable")
  window.details:SetPoint("BOTTOMLEFT", window.who, "BOTTOMRIGHT", 8, 1)
  window.age = window:CreateFontString(nil, "OVERLAY", "GameFontDisableSmall")
  window.age:SetPoint("TOPRIGHT", -PAD, -58)

  local copy = stringBox(WIDTH - 2 * PAD - 6 - 56)
  copy:SetPoint("TOPLEFT", PAD + 6, -76)
  copy:SetScript("OnEditFocusGained", function(self)
    self:HighlightText()
    window.copying = true
    window.copyKey:Show()
  end)
  copy:SetScript("OnKeyDown", function(_, key)
    local copyKey = IsControlKeyDown() or (IsMetaKeyDown and IsMetaKeyDown())
    if window.copying and key == "C" and copyKey then
      -- Let the copy happen first.
      C_Timer.After(0.1, function()
        window:Hide()
        print("WoWGuideMaker: character copied; paste it into the web app.")
      end)
    end
  end)
  -- It's for copying: typing in it puts the string back.
  copy:SetScript("OnTextChanged", function(self, userInput)
    if userInput and window.characterString then
      self:SetText(window.characterString)
      self:HighlightText()
    end
  end)
  hoverText(copy, { "Your character", "Ctrl+C copies it, and the window closes. Paste it into the web app." })
  window.copy = copy
  window.copyKey = window:CreateFontString(nil, "OVERLAY", "GameFontDisableSmall")
  window.copyKey:SetPoint("LEFT", copy, "RIGHT", 10, 0)
  window.copyKey:SetText("Ctrl+C")

  local line = window:CreateTexture(nil, "ARTWORK")
  line:SetColorTexture(0.17, 0.15, 0.13)
  line:SetHeight(1)
  line:SetPoint("TOPLEFT", PAD, -112)
  line:SetPoint("TOPRIGHT", -PAD, -112)

  -- The guide: its parts, and the box to paste the next into.
  label("Guide", -122)
  window.guideName = window:CreateFontString(nil, "OVERLAY", "GameFontHighlightLarge")
  window.guideName:SetPoint("TOPLEFT", PAD, -142)
  window.guideTag = window:CreateFontString(nil, "OVERLAY", "GameFontDisableSmall")
  window.guideTag:SetPoint("BOTTOMLEFT", window.guideName, "BOTTOMRIGHT", 8, 1)
  window.guideCount = window:CreateFontString(nil, "OVERLAY", "GameFontDisableSmall")
  window.guideCount:SetPoint("TOPRIGHT", -PAD, -146)
  window.clear = CreateFrame("Button", nil, window, "UIPanelButtonTemplate")
  window.clear:SetSize(110, 20)
  window.clear:SetPoint("TOPRIGHT", -PAD, -118)
  window.clear:SetText("Remove guides")
  window.clear:SetScript("OnClick", confirmClear)
  hoverText(window.clear, { "Remove guides", "Takes every WoWGuideMaker guide out of RestedXP. The game reloads." })

  local paste = stringBox(WIDTH - 2 * PAD - 6 - 56)
  paste:SetScript("OnEditFocusGained", function()
    window.copying = false
    window.copyKey:Hide()
    window.pasteKey:Show()
  end)
  paste:SetScript("OnEditFocusLost", function()
    window.pasteKey:Hide()
  end)
  paste:SetScript("OnTextChanged", function(self, userInput)
    local text = self:GetText()
    window.placeholder:SetShown(text == "")
    if not userInput then
      return
    end
    if text:find(GUIDE_PREFIX, 1, true) then
      importGuide(text)
    elseif text:find(SNAPSHOT_PREFIX, 1, true) then
      self:SetText("")
      say(RED, "That's a character string: it goes into the web app.",
        "Paste a guide string from the web app's Guide tab here.")
    elseif #text > 40 then
      self:SetText("")
      say(RED, "That isn't a guide string from WoWGuideMaker.", "Copy it again from the web app's Guide tab.")
    end
  end)
  hoverText(paste, { "Paste a guide", "Ctrl+V a guide string from the web app's Guide tab: it's imported at once." })
  window.paste = paste
  window.placeholder = paste:CreateFontString(nil, "OVERLAY", "GameFontDisable")
  window.placeholder:SetPoint("LEFT", 0, 0)
  window.placeholder:SetText("Paste a guide string")
  window.pasteKey = window:CreateFontString(nil, "OVERLAY", "GameFontDisableSmall")
  window.pasteKey:SetPoint("LEFT", paste, "RIGHT", 10, 0)
  window.pasteKey:SetText("Ctrl+V")
  window.pasteKey:Hide()

  window.message = window:CreateFontString(nil, "OVERLAY", "GameFontHighlight")
  window.message:SetWidth(WIDTH - 2 * PAD)
  window.message:SetJustifyH("LEFT")
  window.under = window:CreateFontString(nil, "OVERLAY", "GameFontDisableSmall")
  window.under:SetWidth(WIDTH - 2 * PAD)
  window.under:SetJustifyH("LEFT")
end

-- Open the window: "copy" with the character selected, "paste" with the keyboard in the paste
-- box, or neither (/wgm).
local function showWindow(mode)
  if not window then
    createWindow()
  end
  window.copying = false
  window.copyKey:Hide()
  window.message:SetText("")
  window.under:SetText("")
  window:Show()
  renderCharacter()
  local ok, result = pcall(snapshotString)
  window.characterString = ok and result or nil
  window.copy:SetText(window.characterString or "")
  window.copy:SetCursorPosition(0)
  if ok then
    renderGuide()
    -- Flight paths are read when a flight master's map opens. Without them the guide walks,
    -- and sends you for flight paths you have.
    if next(character().flights) == nil and (UnitLevel("player") or 0) >= FLIGHTS_EXPECTED_LEVEL then
      say(GOLD, "No flight paths recorded yet",
        "Open a flight master's map, then copy your character again.")
    end
  else
    say(RED, "Could not make the string: " .. tostring(result))
  end
  if mode == "copy" then
    copyCharacter()
  elseif mode == "paste" then
    readyToPaste()
  end
end

-- Print what the addon knows; for /wgm status, and when the client can't make strings.
local function printStatus(current)
  local flights = 0
  for _ in pairs(character().flights) do
    flights = flights + 1
  end
  print(("WoWGuideMaker: level %d, %d quests done, %d in the log, %d flight points known, hearth %s."):format(
    current.level or 0, #(current.completed or {}), #(current.log or {}), flights,
    current.bindPosition and current.bind or ((current.bind or "?") .. " (set it again to record where)")))
  if not canEncode() then
    print("WoWGuideMaker: this client can't make copy strings; /reload and use the SavedVariables file.")
  end
end

local function open(mode)
  local current = snapshot()
  for _, problem in ipairs(current.errors) do
    print("WoWGuideMaker: could not read " .. problem)
  end
  if current.discarded then
    print("WoWGuideMaker: this reading looks empty (no XP or position), so the last good snapshot is kept.")
  end
  if not canEncode() then
    printStatus(current)
    return
  end
  showWindow(mode)
end

-- A button on the minimap's edge: left click copies the character, right click pastes a guide.
-- Drag it around the edge; /wgm minimap hides or shows it.
local minimapButton

local function placeMinimapButton()
  local angle = math.rad(WoWGuideMakerDB.minimap.angle or 200)
  local radius = Minimap:GetWidth() / 2 + 5
  minimapButton:ClearAllPoints()
  minimapButton:SetPoint("CENTER", Minimap, "CENTER", math.cos(angle) * radius, math.sin(angle) * radius)
end

local function createMinimapButton()
  local button = CreateFrame("Button", "WoWGuideMakerMinimapButton", Minimap)
  minimapButton = button
  button:SetSize(31, 31)
  button:SetFrameStrata("MEDIUM")
  button:SetFrameLevel(8)
  button:RegisterForClicks("LeftButtonUp", "RightButtonUp")
  button:RegisterForDrag("LeftButton")
  button:SetHighlightTexture("Interface\\Minimap\\UI-Minimap-ZoomButton-Highlight")

  local background = button:CreateTexture(nil, "BACKGROUND")
  background:SetTexture("Interface\\Minimap\\UI-Minimap-Background")
  background:SetSize(20, 20)
  background:SetPoint("TOPLEFT", 7, -5)
  local icon = button:CreateTexture(nil, "ARTWORK")
  -- A spyglass: Forever Dungeon Journal's button has the book (INV_Misc_Book_09) this had,
  -- and the other buttons the player and testers use have their own art (the player: "it is
  -- used by DungeonJournal that we all use").
  icon:SetTexture("Interface\\Icons\\INV_Misc_Spyglass_03")
  icon:SetSize(17, 17)
  icon:SetPoint("TOPLEFT", 7, -6)
  icon:SetTexCoord(0.05, 0.95, 0.05, 0.95)
  local border = button:CreateTexture(nil, "OVERLAY")
  border:SetTexture("Interface\\Minimap\\MiniMap-TrackingBorder")
  border:SetSize(53, 53)
  border:SetPoint("TOPLEFT")

  button:SetScript("OnClick", function(_, mouse)
    open(mouse == "RightButton" and "paste" or "copy")
  end)
  button:SetScript("OnEnter", function(self)
    GameTooltip:SetOwner(self, "ANCHOR_LEFT")
    GameTooltip:SetText("WoWGuideMaker")
    GameTooltip:AddLine("Left-click: copy your character", 1, 1, 1)
    GameTooltip:AddLine("Right-click: paste a guide", 1, 1, 1)
    local guide = currentGuide()
    if guide then
      GameTooltip:AddLine(("%s: %d of %d parts"):format(guide.name, guide.done, guide.total), 0.7, 0.7, 0.7)
    end
    GameTooltip:AddLine("Drag to move", 0.7, 0.7, 0.7)
    GameTooltip:Show()
  end)
  button:SetScript("OnLeave", function()
    GameTooltip:Hide()
  end)
  button:SetScript("OnDragStart", function(self)
    GameTooltip:Hide()
    self:SetScript("OnUpdate", function()
      local x, y = Minimap:GetCenter()
      local cursorX, cursorY = GetCursorPosition()
      local scale = Minimap:GetEffectiveScale()
      WoWGuideMakerDB.minimap.angle = math.deg(math.atan2(cursorY / scale - y, cursorX / scale - x)) % 360
      placeMinimapButton()
    end)
  end)
  button:SetScript("OnDragStop", function(self)
    self:SetScript("OnUpdate", nil)
  end)
  placeMinimapButton()
end

local function showMinimapButton()
  if WoWGuideMakerDB.minimap.hide then
    if minimapButton then
      minimapButton:Hide()
    end
    return
  end
  if not minimapButton then
    createMinimapButton()
  end
  minimapButton:Show()
end

-- After the saved variables are loaded: register the imported guide with RestedXP again, and
-- put the button on the minimap.
local loader = CreateFrame("Frame")
loader:RegisterEvent("PLAYER_LOGIN")
loader:SetScript("OnEvent", function()
  for name, guide in pairs(storedGuides()) do
    local ok, err = registerGuide(guide)
    if not ok then
      print("WoWGuideMaker: couldn't load " .. name .. ": " .. tostring(err))
    end
  end
  WoWGuideMakerDB.minimap = WoWGuideMakerDB.minimap or {}
  showMinimapButton()
end)

SLASH_WOWGUIDEMAKER1 = "/wgm"
SlashCmdList.WOWGUIDEMAKER = function(argument)
  if argument == "status" then
    printStatus(snapshot())
  elseif argument == "minimap" then
    WoWGuideMakerDB.minimap.hide = not WoWGuideMakerDB.minimap.hide
    showMinimapButton()
  elseif argument == "clear" then
    confirmClear()
  else
    open()
  end
end
