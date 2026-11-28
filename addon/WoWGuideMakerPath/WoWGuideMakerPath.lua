-- WoWGuideMakerPath: shows the way along a path planned over the walk grid
-- (docs/pathfinding.md) and records where you actually went, to compare the two.
-- The paths come from `wgm terrain addon`, which writes Paths.lua next to this file.

local ARRIVE = 6 -- yards: close enough to a waypoint to head for the next one
local LOOKAHEAD = 8 -- later waypoints checked, so cutting a corner doesn't stall the arrow
local SAMPLE = 1 -- seconds between recorded positions
local MAX_SAMPLES = 3600
local MAX_RUNS = 20

local state = {
  path = nil, -- the path being walked
  number = nil,
  index = 1, -- the waypoint headed for
  started = nil, -- GetTime() when the run started
  run = nil, -- the run being recorded
  lastSample = 0,
  done = false,
}

local function say(text)
  DEFAULT_CHAT_FRAME:AddMessage("|cff33ccffWGM path:|r " .. text)
end

local function clock(seconds)
  seconds = math.floor(seconds + 0.5)
  return string.format("%d:%02d", math.floor(seconds / 60), seconds % 60)
end

-- The player's world position: instance (map id) and yards, x north and y west.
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
    return instance, pos.x, pos.y
  end
end

local function distance(ax, ay, bx, by)
  return math.sqrt((ax - bx) ^ 2 + (ay - by) ^ 2)
end

-- Puts the game's own map pin on a waypoint, where the client supports it.
local function pin(point)
  if not (C_Map.SetUserWaypoint and UiMapPoint and C_Map.GetMapPosFromWorldPos) then
    return
  end
  local uiMapID = C_Map.GetBestMapForUnit("player")
  local ok, mapID, mapPos = pcall(C_Map.GetMapPosFromWorldPos, state.path.map, CreateVector2D(point.x, point.y), uiMapID)
  if ok and mapID and mapPos then
    pcall(C_Map.SetUserWaypoint, UiMapPoint.CreateFromCoordinates(mapID, mapPos.x, mapPos.y))
    if C_SuperTrack and C_SuperTrack.SetSuperTrackedUserWaypoint then
      pcall(C_SuperTrack.SetSuperTrackedUserWaypoint, true)
    end
  end
end

local function unpin()
  if C_Map.ClearUserWaypoint then
    pcall(C_Map.ClearUserWaypoint)
  end
end

-- The window: an arrow towards the next waypoint, the distance, and what the way is like.
local frame = CreateFrame("Frame", "WoWGuideMakerPathFrame", UIParent, BackdropTemplateMixin and "BackdropTemplate" or nil)
frame:SetSize(300, 86)
frame:SetPoint("TOP", UIParent, "TOP", 0, -140)
frame:SetMovable(true)
frame:EnableMouse(true)
frame:RegisterForDrag("LeftButton")
frame:SetScript("OnDragStart", frame.StartMoving)
frame:SetScript("OnDragStop", function(self)
  self:StopMovingOrSizing()
end)
if frame.SetBackdrop then
  frame:SetBackdrop({
    bgFile = "Interface\\Tooltips\\UI-Tooltip-Background",
    edgeFile = "Interface\\Tooltips\\UI-Tooltip-Border",
    edgeSize = 12,
    insets = { left = 3, right = 3, top = 3, bottom = 3 },
  })
  frame:SetBackdropColor(0, 0, 0, 0.75)
end
frame:Hide()

local arrow = frame:CreateTexture(nil, "ARTWORK")
arrow:SetTexture("Interface\\Minimap\\MinimapArrow")
arrow:SetSize(60, 60)
arrow:SetPoint("LEFT", frame, "LEFT", 8, 0)

local function text(font, y, r, g, b)
  local line = frame:CreateFontString(nil, "OVERLAY", font)
  line:SetPoint("TOPLEFT", frame, "TOPLEFT", 74, y)
  line:SetPoint("RIGHT", frame, "RIGHT", -8, 0)
  line:SetJustifyH("LEFT")
  if r then
    line:SetTextColor(r, g, b)
  end
  return line
end

local title = text("GameFontNormal", -10)
local where = text("GameFontHighlight", -30)
local note = text("GameFontHighlight", -48, 1, 0.6, 0.2)
local timer = text("GameFontDisable", -66)

local function record(x, y, now)
  local run = state.run
  if not run or #run.track >= MAX_SAMPLES * 4 then
    return
  end
  local flags = 0
  if IsSwimming() then
    flags = flags + 1
  end
  if IsFalling() then
    flags = flags + 2
  end
  if IsMounted() then
    flags = flags + 4
  end
  local track = run.track
  track[#track + 1] = math.floor((now - state.started) * 10 + 0.5) / 10
  track[#track + 1] = math.floor(x * 10 + 0.5) / 10
  track[#track + 1] = math.floor(y * 10 + 0.5) / 10
  track[#track + 1] = flags
end

local function reach(index, now)
  local run = state.run
  if run then
    run.reached[#run.reached + 1] = { index = index, t = math.floor((now - state.started) * 10 + 0.5) / 10 }
  end
end

local function update(now)
  local path = state.path
  local instance, x, y = worldPosition()
  if not instance then
    where:SetText("Position unknown here")
    return
  end
  if instance ~= path.map then
    where:SetText("Not on this path's continent")
    return
  end
  if now - state.lastSample >= SAMPLE then
    state.lastSample = now
    record(x, y, now)
  end
  local points = path.points
  if not state.done then
    -- Head for the furthest waypoint already reached among the next few.
    local reached
    for index = state.index, math.min(#points, state.index + LOOKAHEAD) do
      local point = points[index]
      if distance(x, y, point.x, point.y) <= ARRIVE then
        reached = index
      end
    end
    if reached then
      for index = state.index, reached do
        reach(index, now)
      end
      state.index = reached + 1
      if state.index > #points then
        state.done = true
        local took = now - state.started
        if state.run then
          state.run.finished = math.floor(took * 10 + 0.5) / 10
        end
        unpin()
        say(string.format("%s: arrived in %s (planned %s).", path.name, clock(took), clock(path.seconds)))
      else
        pin(points[state.index])
      end
    end
  end
  if state.done then
    title:SetText(path.name)
    where:SetText("Arrived")
    note:SetText("")
    arrow:Hide()
    return
  end
  local point = points[state.index]
  local yards = distance(x, y, point.x, point.y)
  title:SetText(string.format("%s  %d/%d", path.name, state.index, #points))
  if state.index == 1 then
    where:SetText(string.format("%.0f yd to the start", yards))
  else
    where:SetText(string.format("%.0f yd", yards))
  end
  note:SetText(point.note or "")
  timer:SetText(string.format("%s, planned %s in all", clock(now - state.started), clock(path.seconds)))
  local facing = GetPlayerFacing()
  if facing then
    -- Angles count from north towards the west, like the facing.
    arrow:SetRotation(math.atan2(point.y - y, point.x - x) - facing)
    arrow:Show()
  else
    arrow:Hide()
  end
end

local elapsed = 0
frame:SetScript("OnUpdate", function(_, delta)
  elapsed = elapsed + delta
  if elapsed < 0.1 or not state.path then
    return
  end
  elapsed = 0
  update(GetTime())
end)

local function paths()
  return WoWGuideMakerPaths or {}
end

local function start(number)
  local path = paths()[number]
  if not path then
    say("no path " .. tostring(number) .. "; /wgmpath lists them.")
    return
  end
  WoWGuideMakerPathDB = WoWGuideMakerPathDB or {}
  WoWGuideMakerPathDB.runs = WoWGuideMakerPathDB.runs or {}
  local runs = WoWGuideMakerPathDB.runs
  local run = {
    path = path.name,
    started = time(),
    planned = path.seconds,
    track = {},
    reached = {},
    notes = {},
  }
  runs[#runs + 1] = run
  while #runs > MAX_RUNS do
    table.remove(runs, 1)
  end
  state.path = path
  state.number = number
  state.index = 1
  state.started = GetTime()
  state.run = run
  state.lastSample = 0
  state.done = false
  arrow:Show()
  frame:Show()
  pin(path.points[1])
  say(string.format("%s: %d waypoints, planned %s over %d yards.", path.name, #path.points, clock(path.seconds), path.yards or 0))
  if path.check and path.check ~= "" then
    say("Check: " .. path.check)
  end
end

local function stop()
  state.path = nil
  state.run = nil
  frame:Hide()
  unpin()
end

local function list()
  local all = paths()
  if #all == 0 then
    say("no paths yet: run `wgm terrain addon` and /reload.")
    return
  end
  for number, path in ipairs(all) do
    say(string.format("%d. %s (%s, %d waypoints)", number, path.name, clock(path.seconds), #path.points))
  end
  say("/wgmpath <number> to walk one; /wgmpath stuck <words> marks where you are; next, back, stop.")
end

SLASH_WOWGUIDEMAKERPATH1 = "/wgmpath"
SlashCmdList.WOWGUIDEMAKERPATH = function(message)
  local command, rest = string.match(message or "", "^%s*(%S*)%s*(.-)%s*$")
  command = string.lower(command or "")
  if command == "" or command == "list" then
    list()
  elseif tonumber(command) then
    start(tonumber(command))
  elseif command == "stop" then
    stop()
  elseif not state.path then
    say("no path running; /wgmpath lists them.")
  elseif command == "next" then
    state.index = math.min(state.index + 1, #state.path.points)
    pin(state.path.points[state.index])
  elseif command == "back" then
    state.index = math.max(state.index - 1, 1)
    state.done = false
    pin(state.path.points[state.index])
  elseif command == "stuck" or command == "note" then
    local instance, x, y = worldPosition()
    if state.run and instance then
      local notes = state.run.notes
      notes[#notes + 1] = {
        t = math.floor((GetTime() - state.started) * 10 + 0.5) / 10,
        x = math.floor(x * 10 + 0.5) / 10,
        y = math.floor(y * 10 + 0.5) / 10,
        waypoint = state.index,
        text = rest ~= "" and rest or command,
      }
      say(string.format("noted at %.1f, %.1f (waypoint %d).", x, y, state.index))
    end
  else
    list()
  end
end
