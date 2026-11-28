-- WoWGuideMaker
--
-- Records the character's state for re-planning a guide from where you actually are
-- (`wgm replan`), and a small event log for calibrating predictions later:
--   * a snapshot of the character, refreshed on /reload and logout: level, XP, rested XP,
--     position, completed quests, the quest log with objective progress, professions,
--     hearthstone, known flight points;
--   * the hearthstone's position, recorded when you set it at an innkeeper;
--   * known flight points, recorded when you open a flight map;
--   * events with timestamps: quests accepted and turned in, level-ups.
--
-- The snapshot is refreshed every minute while playing and after turn-ins and level-ups.
-- Everything is written to SavedVariables on /reload or logout:
--   WTF/Account/<account>/SavedVariables/WoWGuideMaker.lua
-- `/wgm` prints what the next snapshot will hold.

local VERSION = 1
local HEARTHSTONE = 6948
local MAX_EVENTS = 5000

WoWGuideMakerDB = WoWGuideMakerDB or {}

-- "Realm/Name", or just the name where the client reports no realm (Forever does).
local function characterKey()
  local realm = GetRealmName()
  local name = UnitName("player")
  if realm and realm ~= "" then
    return realm .. "/" .. name
  end
  return name
end

local function character()
  local db = WoWGuideMakerDB
  db.version = VERSION
  db.characters = db.characters or {}
  local key = characterKey()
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

-- Skills with their rank, keyed by skill line id where the client gives it (Forever's
-- C_SkillInfo), else by name; `names` gets each id's name. Lines under collapsed headers in
-- the skills panel aren't listed.
local function professions(names)
  local skills = {}
  if C_SkillInfo and C_SkillInfo.GetNumSkillLines then
    for index = 1, C_SkillInfo.GetNumSkillLines() do
      local line = C_SkillInfo.GetSkillLineInfo(index)
      if line and not line.isHeader then
        skills[line.skillID or line.name] = line.rank
        if line.skillID then
          names[line.skillID] = line.name
        end
      end
    end
    return skills
  end
  if not GetNumSkillLines then
    error("no skill line API")
  end
  for index = 1, GetNumSkillLines() do
    local name, isHeader, _, rank = GetSkillLineInfo(index)
    if name and not isHeader then
      skills[name] = rank
    end
  end
  return skills
end

local function hearthCooldown()
  local getCooldown = (C_Container and C_Container.GetItemCooldown) or GetItemCooldown
  local start, duration = getCooldown(HEARTHSTONE)
  if start and start > 0 and duration and duration > 0 then
    return math.max(0, start + duration - GetTime())
  end
  return 0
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
    skillNames = {},
    professions = nil,
    flights = known,
    errors = errors,
  }
  taken.professions = safe("professions", function()
    return professions(taken.skillNames)
  end)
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
-- (14-17)". The parts of one guide share the name before ", part".
local function partOf(guide)
  local name = guide:match("#name ([^\n]+)") or ""
  local base, number, count = name:match("^(.-), part (%d+)/(%d+) %(")
  if base then
    return base, tonumber(number), tonumber(count)
  end
  return name, 1, 1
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

-- "5 of 11 parts": how many of the current guide's parts are imported.
local function partsImported()
  local count, total = 0, 1
  for _, guide in pairs(storedGuides()) do
    local _, _, of = partOf(guide)
    count, total = count + 1, of
  end
  return count, total
end

local window

-- Addons can't touch the clipboard on Forever (CopyToClipboard is blocked, and reading it was
-- never allowed), so the window does the rest: the character string is selected for Ctrl+C,
-- which closes the window, and a guide string pasted with Ctrl+V is imported at once.
local function copyCharacter()
  local ok, result = pcall(snapshotString)
  if not ok then
    window.status:SetText("Could not make the string: " .. tostring(result))
    return
  end
  window.box:SetText(result)
  window.box:SetFocus()
  window.box:HighlightText()
  window.copying = true
  window.status:SetText("Press Ctrl+C, then paste it into the WoWGuideMaker web app.")
end

local function importGuide(text)
  local guide, problem = decodeGuide(text)
  if not guide then
    window.status:SetText(problem)
    return
  end
  -- Edits to the box after a paste (a stray space) bring the same guide again: once is enough.
  if guide == window.imported then
    return
  end
  window.imported = guide
  -- The parts of one guide are kept together; a different guide replaces them.
  local base = partOf(guide)
  local guides = storedGuides()
  if WoWGuideMakerDB.guideSet ~= base then
    wipe(guides)
    WoWGuideMakerDB.guideSet = base
  end
  guides[guide:match("#name ([^\n]+)") or base] = guide
  -- A long text in the box is slow to show: clear it now that it's read.
  window.box:SetText("")
  local count, total = partsImported()
  local parts = total > 1 and (" (" .. count .. " of " .. total .. " parts imported)") or ""
  local ok, err = registerGuide(guide)
  if ok then
    window.status:SetText("Imported " .. guideName(guide) .. parts
      .. ": pick it in RestedXP (WoWGuideMaker group). /reload if it isn't listed yet.")
  else
    window.status:SetText("Saved " .. guideName(guide) .. parts .. ", but RestedXP said: " .. err
      .. ". It loads again on /reload.")
  end
end

local function readyToPaste()
  window.imported = nil
  window.box:SetText("")
  window.box:SetFocus()
  window.copying = false
  window.status:SetText("Press Ctrl+V to import a guide string from the web app.")
end

local function createWindow()
  window = CreateFrame("Frame", "WoWGuideMakerWindow", UIParent, "BasicFrameTemplateWithInset")
  window:SetSize(560, 380)
  window:SetPoint("CENTER")
  window:SetFrameStrata("DIALOG")
  window:SetMovable(true)
  window:EnableMouse(true)
  window:RegisterForDrag("LeftButton")
  window:SetScript("OnDragStart", window.StartMoving)
  window:SetScript("OnDragStop", window.StopMovingOrSizing)
  tinsert(UISpecialFrames, "WoWGuideMakerWindow")

  local title = window:CreateFontString(nil, "OVERLAY", "GameFontHighlight")
  title:SetPoint("TOP", 0, -6)
  title:SetText("WoWGuideMaker")

  window.help = window:CreateFontString(nil, "OVERLAY", "GameFontNormal")
  window.help:SetPoint("TOPLEFT", 16, -34)
  window.help:SetWidth(528)
  window.help:SetJustifyH("LEFT")
  window.help:SetText("Copy my character: for re-planning in the web app.\n"
    .. "Import guide: paste a guide string from the web app into the box.")

  local scroll = CreateFrame("ScrollFrame", nil, window, "UIPanelScrollFrameTemplate")
  scroll:SetPoint("TOPLEFT", 16, -80)
  scroll:SetPoint("BOTTOMRIGHT", -36, 76)
  local box = CreateFrame("EditBox", nil, scroll)
  box:SetMultiLine(true)
  box:SetMaxLetters(0)
  box:SetFontObject(ChatFontNormal)
  box:SetWidth(500)
  box:SetAutoFocus(false)
  box:SetScript("OnEscapePressed", function()
    window:Hide()
  end)
  box:SetScript("OnKeyDown", function(_, key)
    local copyKey = IsControlKeyDown() or (IsMetaKeyDown and IsMetaKeyDown())
    if window.copying and key == "C" and copyKey then
      -- Let the copy happen first.
      C_Timer.After(0.1, function()
        window:Hide()
        print("WoWGuideMaker: character copied; paste it into the web app.")
      end)
    end
  end)
  box:SetScript("OnTextChanged", function(self, userInput)
    if not userInput then
      return
    end
    window.copying = false
    local text = self:GetText()
    if text:find(GUIDE_PREFIX, 1, true) then
      importGuide(text)
    end
  end)
  scroll:SetScrollChild(box)
  window.box = box

  window.status = window:CreateFontString(nil, "OVERLAY", "GameFontHighlightSmall")
  window.status:SetPoint("BOTTOMLEFT", 16, 50)
  window.status:SetWidth(528)
  window.status:SetJustifyH("LEFT")

  local copy = CreateFrame("Button", nil, window, "UIPanelButtonTemplate")
  copy:SetSize(170, 24)
  copy:SetPoint("BOTTOMLEFT", 16, 16)
  copy:SetText("Copy my character")
  copy:SetScript("OnClick", copyCharacter)

  local import = CreateFrame("Button", nil, window, "UIPanelButtonTemplate")
  import:SetSize(170, 24)
  import:SetPoint("BOTTOMRIGHT", -16, 16)
  import:SetText("Import guide")
  import:SetScript("OnClick", function()
    importGuide(box:GetText())
  end)

  local clear = CreateFrame("Button", nil, window, "UIPanelButtonTemplate")
  clear:SetSize(100, 24)
  clear:SetPoint("BOTTOM", 0, 16)
  clear:SetText("Clear")
  clear:SetScript("OnClick", readyToPaste)
end

-- Open the window: "copy" with the character selected, "paste" with an empty box ready for a
-- guide string, or neither (/wgm) to choose there.
local function showWindow(mode)
  if not window then
    createWindow()
  end
  window.copying = false
  window:Show()
  if mode == "copy" then
    copyCharacter()
  elseif mode == "paste" then
    readyToPaste()
  else
    local base = WoWGuideMakerDB.guideSet
    local count, total = partsImported()
    local parts = total > 1 and (" (" .. count .. " of " .. total .. " parts imported)") or ""
    window.status:SetText(base and count > 0 and ("Current guide: " .. base .. parts) or "")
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
  icon:SetTexture("Interface\\Icons\\INV_Misc_Book_09")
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
    GameTooltip:AddLine("Left click: copy my character for the web app", 1, 1, 1)
    GameTooltip:AddLine("Right click: paste a guide from the web app", 1, 1, 1)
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
  else
    open()
  end
end
