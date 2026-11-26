-- WoWGuideMaker Dump
--
-- Records data only the game client knows, for the WoWGuideMaker importer:
--   * /wgmdump: every UiMap's world position (to convert zone percentages to world yards)
--     and every flight master node's position.
--   * Opening a flight map at a flight master: which nodes connect directly (flight routes
--     are only exposed there). Routes accumulate as you visit flight masters.
--
-- Data is written to SavedVariables on /reload or logout:
--   WTF/Account/<account>/SavedVariables/WoWGuideMakerDump.lua

local MAX_MAP_ID = 3000
local VERSION = 1

WoWGuideMakerDumpDB = WoWGuideMakerDumpDB or {}

local function db()
  local data = WoWGuideMakerDumpDB
  data.version = VERSION
  data.routes = data.routes or {}
  return data
end

-- World position of a point on a UiMap, in yards. `x`/`y` are 0..1 map coordinates.
local function worldPos(uiMapID, x, y)
  local ok, instance, pos = pcall(C_Map.GetWorldPosFromMapPos, uiMapID, CreateVector2D(x, y))
  if ok and instance and pos then
    return instance, pos.x, pos.y
  end
end

local function dumpMaps()
  local maps = {}
  for uiMapID = 1, MAX_MAP_ID do
    local info = C_Map.GetMapInfo(uiMapID)
    if info then
      local entry = { name = info.name, mapType = info.mapType, parent = info.parentMapID }
      local instance, x00, y00 = worldPos(uiMapID, 0, 0)
      local _, x10, y10 = worldPos(uiMapID, 1, 0)
      local _, x01, y01 = worldPos(uiMapID, 0, 1)
      if instance and x10 and x01 then
        entry.instance = instance
        -- World positions of map points (0,0), (1,0) and (0,1). Together they define the
        -- map's placement without assuming which world axis each map axis follows.
        entry.origin = { x00, y00 }
        entry.right = { x10, y10 }
        entry.down = { x01, y01 }
      end
      maps[uiMapID] = entry
    end
  end
  return maps
end

local function dumpTaxiNodes(maps)
  local nodes = {}
  if not (C_TaxiMap and C_TaxiMap.GetTaxiNodesForMap) then
    return nodes
  end
  for uiMapID, entry in pairs(maps) do
    if entry.mapType == Enum.UIMapType.Continent then
      local ok, list = pcall(C_TaxiMap.GetTaxiNodesForMap, uiMapID)
      if ok and list then
        for _, node in ipairs(list) do
          if node.nodeID and node.position then
            local instance, x, y = worldPos(uiMapID, node.position.x, node.position.y)
            nodes[node.nodeID] = {
              name = node.name,
              faction = node.faction,
              uiMap = uiMapID,
              instance = instance,
              x = x,
              y = y,
            }
          end
        end
      end
    end
  end
  return nodes
end

local function dump()
  local data = db()
  local version, build = GetBuildInfo()
  data.build = version .. "." .. build
  data.maps = dumpMaps()
  data.taxiNodes = dumpTaxiNodes(data.maps)
  local mapCount, nodeCount = 0, 0
  for _ in pairs(data.maps) do mapCount = mapCount + 1 end
  for _ in pairs(data.taxiNodes) do nodeCount = nodeCount + 1 end
  print(("WoWGuideMaker: recorded %d maps and %d flight nodes. /reload to save."):format(
    mapCount, nodeCount))
end

-- At a flight master: record each direct hop on the routes to every reachable node.
local function recordRoutes()
  if not (GetTaxiMapID and C_TaxiMap and C_TaxiMap.GetAllTaxiNodes) then
    return
  end
  local ok, nodes = pcall(C_TaxiMap.GetAllTaxiNodes, GetTaxiMapID())
  if not ok or not nodes then
    return
  end
  local nodeBySlot = {}
  for _, node in ipairs(nodes) do
    if node.slotIndex and node.nodeID then
      nodeBySlot[node.slotIndex] = node.nodeID
    end
  end
  local routes = db().routes
  local added = 0
  for _, node in ipairs(nodes) do
    local slot = node.slotIndex
    local hops = slot and GetNumRoutes(slot) or 0
    for hop = 1, hops do
      local from = nodeBySlot[TaxiGetNodeSlot(slot, hop, true)]
      local to = nodeBySlot[TaxiGetNodeSlot(slot, hop, false)]
      if from and to then
        local key = from .. "-" .. to
        if not routes[key] then
          routes[key] = { from, to }
          added = added + 1
        end
      end
    end
  end
  if added > 0 then
    print(("WoWGuideMaker: recorded %d new flight route hops."):format(added))
  end
end

local frame = CreateFrame("Frame")
frame:RegisterEvent("TAXIMAP_OPENED")
frame:SetScript("OnEvent", function(_, event)
  if event == "TAXIMAP_OPENED" then
    -- The taxi route API differs between clients; never break the flight map over it.
    local ok, err = pcall(recordRoutes)
    if not ok then
      print("WoWGuideMaker: could not record flight routes: " .. tostring(err))
    end
  end
end)

SLASH_WOWGUIDEMAKERDUMP1 = "/wgmdump"
SlashCmdList.WOWGUIDEMAKERDUMP = dump
