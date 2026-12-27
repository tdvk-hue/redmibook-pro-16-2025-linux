import QtQuick
import Quickshell
import Quickshell.Io
import Quickshell.Services.Pipewire
import Quickshell.Services.UPower
import qs.Commons
import qs.Commons as Commons
import qs.Ui

BarWidget {
  id: root
  moduleName: "tad.redmi"
  implicitWidth: button.implicitWidth
  implicitHeight: button.implicitHeight

  property bool opened: false
  property string view: "overview" // overview | audio | display | hardware
  property string lastAudioMode: "dynamic"
  property var actionQueue: []
  property int liveBrightnessPct: -1
  property int liveBrightnessNits: -1
  property int maxBacklight: 4000

  readonly property string ctrlBin: Quickshell.env("HOME") + "/.local/bin/redmi-ctrl"
  readonly property string speakerSinkName: "alsa_output.pci-0000_00_1f.3-platform-skl_hda_dsp_generic.HiFi__Speaker__sink"
  readonly property string micSourceName: "alsa_input.pci-0000_00_1f.3-platform-skl_hda_dsp_generic.HiFi__Mic1__source"

  // ------------------------------------------------ 0 ms native PipeWire sync
  readonly property var pwNodes: Pipewire.nodes ? Pipewire.nodes.values : []
  readonly property var pwDefaultSink: Pipewire.defaultAudioSink
  readonly property var pwSource: Pipewire.defaultAudioSource

  readonly property var pwAllAudioNodes: {
    var arr = []
    for (var i = 0; i < pwNodes.length; i++) {
      var n = pwNodes[i]
      if (n && !n.isStream && (n.isSink || n.audio)) arr.push(n)
    }
    if (pwDefaultSink && arr.indexOf(pwDefaultSink) < 0) arr.push(pwDefaultSink)
    if (pwSource && arr.indexOf(pwSource) < 0) arr.push(pwSource)
    return arr
  }

  PwObjectTracker { objects: root.pwAllAudioNodes }

  readonly property var pwVolumeSink: pwDefaultSink

  // The tuning is part of the built-in speakers (WirePlumber links it in front
  // of them), so it is never listed as an output of its own.
  readonly property bool dolbyRunning: {
    for (var i = 0; i < pwNodes.length; i++) {
      var d = pwNodes[i]
      if (d && String(d.name || "") === "redmi_speaker_tuning_out") return true
    }
    return false
  }

  readonly property var pwOutputDevices: {
    var list = []
    var absent = String(root.info.absent_sinks || "").split(" ")
    for (var j = 0; j < pwNodes.length; j++) {
      var n = pwNodes[j]
      if (!n || !n.isSink || n.isStream) continue
      var nm = String(n.name || "")
      if (nm === "redmi_dolby_speaker" || nm === "redmi_speaker_tuning_out" || nm === "quickshell") continue
      if (absent.indexOf(nm) >= 0 && !(pwDefaultSink && String(pwDefaultSink.name || "") === nm)) continue
      list.push(n)
    }
    return list
  }

  // The noise-removed microphone stands in front of the chosen one and is not listed.
  readonly property var pwMicDevices: {
    var absent = String(root.info.absent_sources || "").split(" ")
    return pwNodes.filter(function (n) {
      var nm = n ? String(n.name || "") : ""
      return n && n.audio && !n.isSink && !n.isStream && nm !== "redmi_ai_mic" && nm !== "quickshell"
             && !/\.monitor$/.test(nm) && (absent.indexOf(nm) < 0 || nm === root.currentMic)
    })
  }
  readonly property string currentMic: {
    var nm = pwSource ? String(pwSource.name || "") : ""
    return nm !== "" && nm !== "redmi_ai_mic" ? nm : String(root.info.mic_source || root.micSourceName)
  }
  function selectMic(name) { runAction(["mic-source", name], { mic_source: name }) }

  // Minutes left on battery, in steps of ten; 0 when plugged in or not known yet.
  readonly property int batteryMinutes: {
    var d = UPower.displayDevice
    return d && !root.info.ac && d.timeToEmpty > 0 ? Math.max(10, Math.round(d.timeToEmpty / 600) * 10) : 0
  }

  readonly property var pwHardwareMic: {
    for (var i = 0; i < pwNodes.length; i++) {
      var n = pwNodes[i]
      if (n && !n.isSink && !n.isStream && String(n.name || "") === root.micSourceName)
        return n
    }
    return null
  }

  readonly property int liveVolumePct: (pwVolumeSink && pwVolumeSink.audio)
      ? Math.max(0, Math.min(100, Math.round(pwVolumeSink.audio.volume * 100)))
      : (root.info.volume_pct !== undefined ? root.info.volume_pct : 50)
  readonly property bool liveSpeakerMuted: (pwVolumeSink && pwVolumeSink.audio)
      ? !!pwVolumeSink.audio.muted
      : !!root.info.speaker_muted
  readonly property int liveMicPct: (pwSource && pwSource.audio)
      ? Math.max(0, Math.min(100, Math.round(pwSource.audio.volume * 100)))
      : (root.info.mic_pct !== undefined ? root.info.mic_pct : 100)
  readonly property bool liveMicMuted: (pwSource && pwSource.audio)
      ? !!pwSource.audio.muted
      : !!root.info.mic_muted
  readonly property bool liveOnSpeakers: pwDefaultSink
      ? (String(pwDefaultSink.name || "") === "redmi_dolby_speaker" || String(pwDefaultSink.name || "") === root.speakerSinkName)
      : !!root.info.on_speakers

  readonly property int shownBrightnessPct: root.liveBrightnessPct >= 0 ? root.liveBrightnessPct : (root.info.brightness_pct || 50)
  readonly property int shownBrightnessNits: root.liveBrightnessNits >= 0 ? root.liveBrightnessNits : (root.info.brightness_nits || 250)

  function toggleSpeakerMute() {
    if (pwVolumeSink && pwVolumeSink.audio) {
      pwVolumeSink.audio.muted = !pwVolumeSink.audio.muted
    } else {
      root.runAction(["mute-toggle"], { speaker_muted: !root.liveSpeakerMuted })
    }
  }

  function setSpeakerVolume(pct) {
    var clamped = Math.max(0, Math.min(100, Math.round(pct)))
    if (pwVolumeSink && pwVolumeSink.audio) {
      if (pwVolumeSink.audio.muted && clamped > 0) pwVolumeSink.audio.muted = false
      pwVolumeSink.audio.volume = clamped / 100.0
    } else {
      root.runAction(["volume", String(clamped)], { volume_pct: clamped, speaker_muted: false })
    }
  }

  function toggleMicMute() {
    var want = !root.liveMicMuted
    if (pwSource && pwSource.audio) {
      pwSource.audio.muted = want
      if (pwHardwareMic && pwHardwareMic !== pwSource && pwHardwareMic.audio)
        pwHardwareMic.audio.muted = want
    } else {
      root.runAction(["mic-toggle"], { mic_muted: want })
    }
  }

  function setMicVolume(pct) {
    var clamped = Math.max(0, Math.min(100, Math.round(pct)))
    if (pwSource && pwSource.audio) {
      if (clamped > 0) {
        pwSource.audio.muted = false
        if (pwHardwareMic && pwHardwareMic.audio) pwHardwareMic.audio.muted = false
      }
      pwSource.audio.volume = clamped / 100.0
    } else {
      root.runAction(["mic-volume", String(clamped)], { mic_pct: clamped, mic_muted: false })
    }
  }

  function selectOutputSink(node) {
    if (!node) return
    Pipewire.preferredDefaultAudioSink = node
    if (node.id !== undefined && node.name) {
      Quickshell.execDetached(["omarchy-audio-output-set-default", String(node.id), String(node.name)])
    }
  }

  function selectOutput(name) {
    selectOutputSink(pwOutputDevices.find(function (d) { return String(d.name) === name }))
  }

  function sinkLabel(node) {
    if (!node) return ""
    var nm = String(node.name || "")
    if (nm === root.speakerSinkName) return strings.t("audio.builtin")
    if (nm === root.micSourceName) return strings.t("mic.builtin")
    if (/skl_hda_dsp_generic.*Headphones/.test(nm)) return strings.t("audio.headphones")
    if (/skl_hda_dsp_generic.*Mic2/.test(nm)) return strings.t("mic.jack")
    var hdmi = nm.match(/skl_hda_dsp_generic.*HDMI(\d)/)
    if (hdmi) return node.nickname && !/hd.?audio|hdmi|skl/i.test(node.nickname) ? String(node.nickname) : strings.t("audio.screen").arg(hdmi[1])
    var d = String(node.description || node.nickname || nm)
    return d
  }

  readonly property string currentOutput: {
    var nm = pwDefaultSink ? String(pwDefaultSink.name || "") : ""
    return nm === "redmi_dolby_speaker" ? speakerSinkName : nm
  }

  function setBrightness(pct) {
    liveBrightnessPct = pct
    liveBrightnessNits = Math.round(pct / 100 * 497)
    runAction(["brightness", String(pct)], { brightness_pct: pct, brightness_nits: liveBrightnessNits })
  }

  function setDolby(on) {
    var mode = on ? lastAudioMode : "off"
    runAction(["audio", on ? "on" : "off"], { audio_mode: mode, audio_playing_mode: mode })
  }

  function setSoundSwitch(name, on) {
    var patch = {}
    patch["audio_" + name] = on
    runAction(["audio-switch", name, on ? "1" : "0"], patch)
  }

  function setAmbient(name, on) {
    var patch = {}
    patch[name] = on
    // Each of these decides the warmth on screen, so one replaces the other.
    if (on && name === "true_tone") patch.eye_care = false
    if (on && name === "eye_care") patch.true_tone = false
    if (name !== "auto_brightness") { patch.manual_temp = 0; root.heldWarmth = 0 }
    runAction(["ambient", name, on ? "1" : "0"], patch)
  }

  // The tone just chosen, until the service has had time to follow.
  property int heldWarmth: 0
  Timer { id: warmthHold; interval: 4000; onTriggered: root.heldWarmth = 0 }

  function setWarmth(k) {
    var set = k >= 6450 ? 0 : k
    root.heldWarmth = set || 6500
    warmthHold.restart()
    runAction(["temp", String(k)], { manual_temp: set, true_tone: false, eye_care: false, applied_k: set || null })
  }

  function flip(command, key) {
    var patch = {}
    patch[key] = !info[key]
    runAction([command, patch[key] ? "1" : "0"], patch)
  }

  // ------------------------------------------------ Live backlight sysfs sync
  FileView {
    id: maxBlFile
    path: "/sys/class/backlight/intel_backlight/max_brightness"
    printErrors: false
    onLoaded: {
      var n = parseInt(String(text() || "").trim(), 10)
      if (n > 0) root.maxBacklight = n
    }
  }

  FileView {
    id: curBlFile
    path: "/sys/class/backlight/intel_backlight/brightness"
    printErrors: false
    onLoaded: {
      var n = parseInt(String(text() || "").trim(), 10)
      if (n >= 0 && root.maxBacklight > 0) {
        root.liveBrightnessPct = Math.round(n / root.maxBacklight * 100)
        root.liveBrightnessNits = Math.round(n / root.maxBacklight * 497)
      }
    }
  }

  FileView {
    id: cfgWatch
    path: Quickshell.env("HOME") + "/.local/state/redmi-control/config.json"
    watchChanges: true
    printErrors: false
    onFileChanged: if (root.opened) root.refresh(true)
  }

  Timer {
    interval: 350
    running: root.opened
    repeat: true
    onTriggered: curBlFile.reload()
  }

  // ------------------------------------------------ Telemetry state & Dolby EQ
  property var info: ({
    perf: "smart",
    perf_ui: "smart",
    high_ac: false,
    ac: true,
    cpu_temp: null,
    nvme_temp: null,
    nvme1_temp: null,
    nvme2_temp: null,
    wifi_temp: null,
    cpu_ghz: null,
    gpu_mhz: null,
    gpu_max_mhz: 2250,
    ram_used_gb: null,
    ram_free_gb: null,
    ram_total_gb: null,
    ram_pct: null,
    power_w: null,
    psys_w: null,
    charge_w: 0,
    pl1_w: null,
    bat_pct: null,
    bat_status: "",
    bat_health_pct: null,
    bat_full_wh: null,
    bat_design_wh: null,
    bat_volts: null,
    bat_model: "",
    stay_awake: false,
    touchpad_on: true,
    has_mic_led: true,
    has_driver: true,
    mic_muted: false,
    mic_pct: 100,
    ai_mic: false,
    auto_ac_profile: true,
    charge_limit: 70,
    top_up_once: false,
    audio_mode: "dynamic",
    audio_playing_mode: "dynamic",
    audio_auto: false,
    audio_tone: null,
    audio_slot: 1,
    audio_eq: [0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    audio_surround: false,
    audio_dialogue: false,
    audio_leveler: false,
    audio_curve: [],
    on_speakers: true,
    volume_pct: 50,
    speaker_muted: false,
    display_hz: 165,
    bit10: true,
    display_color: "vivid",
    display_vrr: 0,
    brightness_pct: 50,
    brightness_nits: 250,
    auto_brightness: false,
    true_tone: false,
    eye_care: false,
    manual_temp: 0,
    lux: null,
    kelvin: null,
    applied_k: null,
    has_ambient: true
  })

  Commons.Translations {
    id: strings
    directory: Qt.resolvedUrl("i18n")
  }

  function close() { opened = false }
  function open() { opened = true }
  function toggle() { opened = !opened }
  function switchPanel(direction) {
    if (bar && typeof bar.switchPanelFrom === "function") return bar.switchPanelFrom(root, direction)
    return false
  }

  IpcHandler {
    target: "tadredmi"
    function toggle() { root.toggle() }
    function open() { root.open() }
    // Opens on a tab: overview, audio, display or hardware.
    function show(tab: string) { root.open(); if (["overview", "audio", "display", "hardware"].indexOf(tab) >= 0) root.view = tab }
    function close() { root.close() }
  }

  property int actionGen: 0

  Process {
    id: statusProc
    property int pollGen: 0
    command: [root.ctrlBin, "status"]
    stdout: StdioCollector {
      waitForEnd: true
      onStreamFinished: {
        // Ignore stale polls launched before a newer action or while an action/cooldown is active
        if (statusProc.pollGen !== root.actionGen || actionProc.running || root.actionQueue.length > 0 || refreshAfterAction.running) {
          if (!actionProc.running && root.actionQueue.length === 0 && !refreshAfterAction.running) {
            refreshAfterAction.restart()
          }
          return
        }
        try {
          var parsed = JSON.parse(String(text || "").trim())
          if (parsed && typeof parsed === "object") {
            // Merge into existing info so `--fast` polls never erase full-status fields
            var merged = {}
            for (var k in root.info) merged[k] = root.info[k]
            for (var pk in parsed) merged[pk] = parsed[pk]
            if (merged.audio_mode && merged.audio_mode !== "off")
              root.lastAudioMode = merged.audio_mode
            root.info = merged
          }
        } catch (e) {}
      }
    }
  }

  Process {
    id: actionProc
    onExited: function (exitCode) {
      if (exitCode !== 0) {
        root.heldWarmth = 0
        Quickshell.execDetached(["notify-send", "-a", "REDMI", "-u", "low", strings.t("title"), strings.t("action.failed")])
      }
      if (root.actionQueue.length > 0) {
        var next = root.actionQueue[0]
        root.actionQueue = root.actionQueue.slice(1)
        actionProc.command = [root.ctrlBin].concat(next)
        actionProc.running = true
      } else {
        refreshAfterAction.restart()
      }
    }
  }
  Timer { id: refreshAfterAction; interval: 80; onTriggered: root.refresh() }

  function refresh(fast) {
    if (!statusProc.running) {
      statusProc.pollGen = root.actionGen
      statusProc.command = fast ? [root.ctrlBin, "status", "--fast"] : [root.ctrlBin, "status"]
      statusProc.running = true
    }
  }

  function runAction(args, patch) {
    root.actionGen += 1
    refreshAfterAction.stop()
    if (patch) {
      var next = {}
      for (var k in root.info) next[k] = root.info[k]
      for (var p in patch) next[p] = patch[p]
      if (next.audio_mode && next.audio_mode !== "off") root.lastAudioMode = next.audio_mode
      root.info = next
    }
    if (actionProc.running) {
      // A new value replaces the last one waiting if it is for the same thing.
      // Anything further back stays: a sound change belongs to the mode or
      // personal slot chosen just before it.
      var about = function (item) {
        return item[0] === "ambient" || item[0] === "audio-switch" ? item[0] + ":" + item[1] : item[0]
      }
      var q = root.actionQueue.slice()
      if (q.length > 0 && about(q[q.length - 1]) === about(args)) q.pop()
      q.push(args)
      root.actionQueue = q
    } else {
      actionProc.command = [root.ctrlBin].concat(args)
      actionProc.running = true
    }
  }

  Component.onCompleted: {
    maxBlFile.reload()
    curBlFile.reload()
    root.refresh()
  }

  onOpenedChanged: {
    if (root.opened) {
      root.view = "overview"
      panel.cursor = null
      curBlFile.reload()
      root.refresh()
    }
  }

  // Full refresh now and then: picks up a screen or headset plugged in meanwhile.
  Timer {
    interval: 5000
    running: root.opened
    repeat: true
    onTriggered: root.refresh()
  }

  // Keep the tooltip right after Fn+K or a charger change.
  Timer {
    interval: 15000
    running: !root.opened
    repeat: true
    onTriggered: root.refresh(true)
  }

  Timer {
    interval: 1500
    running: root.opened
    repeat: true
    onTriggered: root.refresh(true)
  }

  function perfLabel(p) {
    if (p === "quiet" || p === "saver" || p === "smart" || p === "turbo" || p === "extreme")
      return strings.t("perf." + p)
    return strings.t("perf.smart")
  }

  function fmtDb(v) {
    var n = Math.round(Number(v || 0) * 10) / 10
    if (Math.abs(n) < 0.05) return "0 dB"
    return (n > 0 ? "+" : "−") + Commons.I18n.formatNumber(Math.abs(n), Math.abs(n) % 1 ? 1 : 0) + " dB"
  }

  function reveal(item) {
    if (!item) return
    var y = item.mapToItem(panel, 0, 0).y
    if (y < Style.space(72)) { panelFlick.contentY = 0; return } // the tabs: show the title above them too
    var top = Math.min(panelFlick.contentY, y - Style.space(12))
    var wanted = Math.max(top, y + item.height + Style.space(44) - panelFlick.height) // clear of the fade
    panelFlick.contentY = Math.max(0, Math.min(panelFlick.contentHeight - panelFlick.height, wanted))
  }

  // ------------------------------------------------------------------- bar
  WidgetButton {
    id: button
    anchors.fill: parent
    bar: root.bar
    text: "\u{F0322}"
    tooltipText: root.opened ? "" : strings.t("tooltip")
      .arg(root.perfLabel(root.info.perf))
      .arg("Dolby " + strings.t(root.info.audio_mode === "off" ? "off" : "mode." + root.info.audio_mode).toLowerCase())
    onPressed: function (mouseButton) {
      if (mouseButton === Qt.LeftButton) root.toggle()
    }
  }

  // ------------------------------------------------------------------ panel
  KeyboardPanel {
    id: popup
    anchorItem: button
    owner: root
    bar: root.bar
    open: root.opened
    focusTarget: keyCatcher
    contentWidth: popup.fittedContentWidth(Style.space(500))
    contentHeight: popup.fittedContentHeight(panel.implicitHeight)

    PanelKeyCatcher {
      id: keyCatcher
      anchors.fill: parent
      onMoveRequested: function (dx, dy) {
        panel.move(dx, dy)
        root.reveal(panel.cursor)
      }
      onActivateRequested: function () { panel.press(); root.reveal(panel.cursor) }
      onCloseRequested: root.close()
      onTabRequested: function (direction) { root.switchPanel(direction) }

      Flickable {
        id: panelFlick
        anchors.fill: parent
        contentWidth: width
        contentHeight: panel.implicitHeight
        clip: true
        boundsBehavior: Flickable.StopAtBounds
        flickableDirection: Flickable.VerticalFlick
        interactive: contentHeight > height

        ControlPanel {
          id: panel
          width: panelFlick.width
          hub: root
          strings: strings
        }
      }
      // More below: fades out at the end.
      Rectangle {
        anchors.left: parent.left; anchors.right: parent.right; anchors.bottom: parent.bottom
        height: Style.space(36)
        opacity: panelFlick.contentHeight - panelFlick.height - panelFlick.contentY > 6 ? 1 : 0
        visible: opacity > 0
        Behavior on opacity { NumberAnimation { duration: Style.duration(140) } }
        gradient: Gradient {
          GradientStop { position: 0; color: Util.alpha(Commons.Color.popups.background, 0) }
          GradientStop { position: 0.75; color: Commons.Color.popups.background }
        }
        Text {
          anchors.horizontalCenter: parent.horizontalCenter
          anchors.bottom: parent.bottom
          text: "\u{F0140}"
          color: Commons.Color.popups.text
          font.family: Style.font.family
          font.pixelSize: Style.font.heading
        }
      }
    }
  }
}
