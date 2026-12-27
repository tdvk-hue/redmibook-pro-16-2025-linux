-- REDMI Book Pro 16 2025: the speaker tuning and the built-in speakers are one
-- output. While both are there the tuning is the default whenever the speakers
-- would be, so the volume is applied before it (as loud and full at low volume
-- as at high). Without the speakers (headphones in) it is never chosen.
cutils = require ("common-utils")
TUNING = "redmi_dolby_speaker"
SPEAKERS = "alsa_output.pci-0000_00_1f.3-platform-skl_hda_dsp_generic.HiFi__Speaker__sink"
HEADPHONES = "alsa_output.pci-0000_00_1f.3-platform-skl_hda_dsp_generic.HiFi__Headphones__sink"

local function has (nodes, name)
  for _, p in ipairs (nodes) do
    if p ["node.name"] == name then
      return true
    end
  end
  return false
end

local function sinks (event)
  if event:get_properties () ["default-node.type"] ~= "audio.sink" then
    return nil
  end
  local nodes = event:get_data ("available-nodes")
  return nodes and nodes:parse ()
end

SimpleEventHook {
  name = "redmi/no-tuning-without-speakers",
  before = { "default-nodes/find-selected-default-node",
             "default-nodes/find-stored-default-node",
             "default-nodes/find-best-default-node" },
  interests = {
    EventInterest { Constraint { "event.type", "=", "select-default-node" } },
  },
  execute = function (event)
    local nodes = sinks (event)
    if not nodes or has (nodes, SPEAKERS) then
      return
    end
    local kept = {}
    for _, p in ipairs (nodes) do
      if p ["node.name"] ~= TUNING then
        table.insert (kept, Json.Object (p))
      end
    end
    event:set_data ("available-nodes", Json.Array (kept))
  end
}:register ()

SimpleEventHook {
  name = "redmi/speakers-through-tuning",
  after = { "default-nodes/find-selected-default-node",
            "default-nodes/find-stored-default-node",
            "default-nodes/find-best-default-node" },
  before = { "default-nodes/apply-default-node" },
  interests = {
    EventInterest { Constraint { "event.type", "=", "select-default-node" } },
  },
  execute = function (event)
    local nodes = sinks (event)
    if not nodes then
      return
    end
    local selected = event:get_data ("selected-node")
    -- Picked the laptop's own sound: stay with it when the tuning restarts or
    -- headphones go in, instead of moving to a screen picked some time earlier.
    local picked = cutils.get_default_metadata_object ():find (0, "default.configured.audio.sink")
    picked = picked and Json.Raw (picked):parse ().name
    if picked == TUNING or picked == SPEAKERS then
      selected = has (nodes, SPEAKERS) and SPEAKERS or has (nodes, HEADPHONES) and HEADPHONES or selected
    end
    if selected == SPEAKERS and has (nodes, TUNING) then
      selected = TUNING
    end
    event:set_data ("selected-node", selected)
  end
}:register ()

-- The volume is set on the tuning and the speakers stand at 100 %. If the tuning
-- dies, the apps move to the speakers, so those must be turned down at once.
mixer = Plugin.find ("mixer-api")
mixer ["scale"] = "cubic"
tuning_id = nil
last = nil

nodes_om = ObjectManager {
  Interest { type = "node", Constraint { "node.name", "c", TUNING, SPEAKERS } }
}

local function remember ()
  local v = tuning_id and mixer:call ("get-volume", tuning_id)
  if v then
    last = { volume = v.volume, mute = v.mute }
  end
end

mixer:connect ("changed", function (_, id)
  if id == tuning_id then
    remember ()
  end
end)

nodes_om:connect ("object-added", function (_, node)
  if node.properties ["node.name"] == TUNING then
    tuning_id = node ["bound-id"]
    remember ()
  elseif last and not tuning_id then
    -- A moment later, or WirePlumber puts back the 100 % it remembers.
    local id = node ["bound-id"]
    Core.timeout_add (150, function ()
      if not tuning_id then
        mixer:call ("set-volume", id, last)
      end
      return false
    end)
  end
end)

nodes_om:connect ("object-removed", function (om, node)
  if node.properties ["node.name"] ~= TUNING then
    return
  end
  tuning_id = nil
  local speakers = om:lookup { Constraint { "node.name", "=", SPEAKERS } }
  if speakers and last then
    mixer:call ("set-volume", speakers ["bound-id"], last)
  end
end)

nodes_om:activate ()
