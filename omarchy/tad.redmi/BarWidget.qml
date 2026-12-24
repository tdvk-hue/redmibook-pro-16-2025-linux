import QtQuick
import Quickshell
import Quickshell.Io
import Quickshell.Services.Pipewire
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
  property var tempHistory: []
  property var powerHistory: []
  property int liveBrightnessPct: -1
  property int liveBrightnessNits: -1
  property int maxBacklight: 4000

  readonly property string ctrlBin: Quickshell.env("HOME") + "/.local/bin/redmi-ctrl"
  readonly property string speakerSinkName: "alsa_output.pci-0000_00_1f.3-platform-skl_hda_dsp_generic.HiFi__Speaker__sink"
  readonly property string micSourceName: "alsa_input.pci-0000_00_1f.3-platform-skl_hda_dsp_generic.HiFi__Mic1__source"
  readonly property color accent: Commons.Color.accent
  readonly property color ink: Commons.Color.popups.text
  readonly property color okColor: "#30d158"
  readonly property color warnColor: "#ff9f0a"
  readonly property color hotColor: "#ff453a"
  readonly property color coolColor: "#64d2ff"

  // ------------------------------------------------ 0 ms native PipeWire sync
  readonly property var pwNodes: Pipewire.nodes ? Pipewire.nodes.values : []
  readonly property var pwDefaultSink: Pipewire.defaultAudioSink
  readonly property var pwSource: Pipewire.defaultAudioSource

  readonly property var pwAllAudioNodes: {
    var arr = []
    for (var i = 0; i < pwNodes.length; i++) {
      var n = pwNodes[i]
      if (n && !n.isStream && (n.isSink || n.isAudio)) arr.push(n)
    }
    if (pwDefaultSink && arr.indexOf(pwDefaultSink) < 0) arr.push(pwDefaultSink)
    if (pwSource && arr.indexOf(pwSource) < 0) arr.push(pwSource)
    return arr
  }

  PwObjectTracker { objects: root.pwAllAudioNodes }

  readonly property var pwVolumeSink: {
    if (!pwDefaultSink) return null
    if (String(pwDefaultSink.name || "") === "redmi_dolby_speaker") {
      for (var i = 0; i < pwNodes.length; i++) {
        var n = pwNodes[i]
        if (n && n.isSink && !n.isStream && String(n.name || "") === root.speakerSinkName)
          return n
      }
    }
    return pwDefaultSink
  }

  readonly property var pwOutputDevices: {
    var list = []
    var hasDolby = false
    for (var i = 0; i < pwNodes.length; i++) {
      var d = pwNodes[i]
      if (d && d.isSink && !d.isStream && String(d.name || "") === "redmi_dolby_speaker") {
        hasDolby = true; break
      }
    }
    for (var j = 0; j < pwNodes.length; j++) {
      var n = pwNodes[j]
      if (!n || !n.isSink || n.isStream) continue
      var nm = String(n.name || "")
      if (nm === "redmi_dolby_speaker_out" || nm === "quickshell") continue
      if (hasDolby && nm === root.speakerSinkName) continue
      if (nm.indexOf("HDMI") >= 0 && pwDefaultSink && String(pwDefaultSink.name || "") !== nm) continue
      list.push(n)
    }
    return list
  }

  readonly property var pwHardwareMic: {
    for (var i = 0; i < pwNodes.length; i++) {
      var n = pwNodes[i]
      if (n && !n.isSink && !n.isStream && String(n.name || "") === root.micSourceName)
        return n
    }
    return null
  }

  PwNodePeakMonitor {
    id: micPeak
    node: root.pwSource
    enabled: root.opened && root.view === "overview" && !!root.pwSource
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
      if (pwSource.audio.muted && clamped > 0) pwSource.audio.muted = false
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

  function sinkLabel(node) {
    if (!node) return ""
    var nm = String(node.name || "")
    if (nm === "redmi_dolby_speaker") return "REDMI Dolby"
    var d = String(node.description || node.nickname || nm)
    if (d.length > 26) d = d.slice(0, 25) + "…"
    return d
  }

  function sinkIcon(node) {
    var nm = String((node && node.name) || "").toLowerCase()
    if (nm.indexOf("bluez") >= 0) return "\u{F02CB}"
    if (nm.indexOf("hdmi") >= 0) return "\u{F0379}"
    if (nm.indexOf("headphone") >= 0) return "\u{F02CB}"
    return "\u{F057E}"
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
    perf: "balanced",
    perf_ui: "balanced",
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
    bass_db: 0.0,
    treble_db: 0.0,
    loudness: "normal",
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

  // 20-band TM2409 acoustic EQ response (47 Hz .. 20 kHz, band 6 = 844 Hz crossover)
  // Matches rust/src/fir.rs MAIN_DB / MOVIE_DELTA / VOICE_DB curves directly.
  readonly property var eqCurves: ({
    dynamic: [5.0, 8.0, 8.0, 6.0, 1.0, -1.0, 0.0, 0.0, 3.0, 3.0, 2.0, 0.0, 0.0, 3.0, 3.0, 4.0, 6.0, 9.0, 8.0, 6.0],
    music:   [5.0, 8.0, 8.0, 6.0, 1.0, -1.0, 0.0, 0.0, 3.0, 3.0, 2.0, 0.0, 0.0, 3.0, 3.0, 4.0, 6.0, 9.0, 8.0, 6.0],
    movie:   [5.5, 9.0, 8.5, 6.0, 1.0, -1.0, 0.0, 0.5, 4.0, 4.0, 3.0, 0.5, 0.0, 3.5, 3.5, 4.5, 6.0, 9.0, 8.0, 6.0],
    voice:   [0.0, 0.0, 0.0, 0.0, 6.0,  1.0, 0.0, 0.0, 3.0, 3.0, 2.0, 0.0, 0.0, 3.0, 3.0, 4.0, 0.0, 0.0, 0.0, 0.0],
    off:     [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
  })

  readonly property var liveCurve: {
    var mode = root.info.audio_mode || "off"
    var base = eqCurves[mode] || eqCurves.off
    if (mode === "off") return base
    var b = Number(root.info.bass_db || 0)
    var t = Number(root.info.treble_db || 0)
    var out = []
    for (var i = 0; i < base.length; i++) {
      var w = i < 6 ? b : (i === 6 ? (b + t) * 0.5 : t)
      out.push(base[i] + w)
    }
    return out
  }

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
            if (merged.cpu_temp !== null && merged.cpu_temp !== undefined) {
              var th = root.tempHistory.slice(-35)
              th.push(Number(merged.cpu_temp))
              root.tempHistory = th
            }
            var pw = merged.psys_w !== null && merged.psys_w !== undefined ? merged.psys_w : merged.power_w
            if (pw !== null && pw !== undefined) {
              var ph = root.powerHistory.slice(-35)
              ph.push(Number(pw))
              root.powerHistory = ph
            }
          }
        } catch (e) {}
      }
    }
  }

  Process {
    id: actionProc
    onExited: {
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
      var dedupKey = function (item) {
        return item[0] === "ambient" && item.length > 1 ? (item[0] + ":" + item[1]) : item[0]
      }
      var targetKey = dedupKey(args)
      var q = root.actionQueue.filter(function (item) { return dedupKey(item) !== targetKey })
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
      curBlFile.reload()
      root.refresh()
    }
  }

  Timer {
    interval: 1500
    running: root.opened
    repeat: true
    onTriggered: root.refresh(true)
  }

  function perfLabel(p) {
    if (p === "smart-quiet") return strings.t("perf.smartQuiet")
    if (p === "smart-balanced") return strings.t("perf.smartBalanced")
    if (p === "quiet" || p === "balanced" || p === "smart" || p === "turbo" || p === "extreme")
      return strings.t("perf." + p)
    return strings.t("perf.balanced")
  }

  function fmtDb(v) {
    var n = Math.round(Number(v || 0) * 10) / 10
    if (Math.abs(n) < 0.05) return "0 dB"
    return (n > 0 ? "+" : "−") + Commons.I18n.formatNumber(Math.abs(n), Math.abs(n) % 1 ? 1 : 0) + " dB"
  }

  function stepView(dx) {
    var order = ["overview", "audio", "display", "hardware"]
    var i = order.indexOf(root.view)
    root.view = order[(i + dx + order.length) % order.length]
  }

  function scrollBy(dy) {
    var maxY = Math.max(0, panelFlick.contentHeight - panelFlick.height)
    panelFlick.contentY = Math.max(0, Math.min(maxY, panelFlick.contentY + dy * Style.space(48)))
  }

  // ------------------------------------------------------------------- bar
  WidgetButton {
    id: button
    anchors.fill: parent
    bar: root.bar
    text: "\u{F0322}"
    tooltipText: root.opened ? "" : strings.t("tooltip")
      .arg(root.perfLabel(root.info.perf))
      .arg(strings.t("audio." + (root.info.audio_mode || "off")))
    onPressed: function (mouseButton) {
      if (mouseButton === Qt.LeftButton) root.toggle()
    }
  }

  // -------------------------------------------------------- reusable parts
  component Label: Text {
    textFormat: Text.PlainText
    color: Commons.Color.popups.text
    font.family: Style.font.family
    font.pixelSize: Style.font.body
  }

  component SectionTitle: Text {
    textFormat: Text.PlainText
    color: Util.alpha(Commons.Color.popups.text, 0.56)
    font.family: Style.font.family
    font.pixelSize: Style.font.caption
    font.weight: Font.DemiBold
    font.letterSpacing: 0.4
  }

  component BentoCard: Rectangle {
    radius: Math.max(9, Style.cornerRadius + 3)
    color: Util.alpha(Commons.Color.popups.text, 0.042)
    border.width: 1
    border.color: Util.alpha(Commons.Color.popups.text, 0.065)
  }

  component StatTile: Rectangle {
    id: tile
    property string label: ""
    property string value: "--"
    property string unit: ""
    property string sub: ""
    property string sub2: ""
    property real ratio: 0 // 0..1 micro progress bar
    property color barColor: Commons.Color.accent
    radius: Math.max(9, Style.cornerRadius + 2)
    color: Util.alpha(Commons.Color.popups.text, 0.048)
    border.width: 1
    border.color: Util.alpha(Commons.Color.popups.text, 0.07)
    implicitHeight: Style.spaceReal(92)

    Column {
      id: tileCol
      x: Style.spaceReal(11)
      y: Style.spaceReal(9)
      width: parent.width - Style.spaceReal(22)
      spacing: Style.spaceReal(2)

      Row {
        spacing: Style.spaceReal(5)
        Rectangle {
          width: Style.spaceReal(6); height: width; radius: width / 2
          anchors.verticalCenter: parent.verticalCenter
          color: tile.barColor
        }
        Label {
          text: tile.label
          font.pixelSize: Math.max(10, Style.font.caption - 0.5)
          color: Util.alpha(Commons.Color.popups.text, 0.58)
        }
      }

      Row {
        spacing: Style.spaceReal(2)
        Label {
          text: tile.value
          font.pixelSize: Style.font.title
          font.weight: Font.Bold
        }
        Label {
          visible: tile.unit !== ""
          text: tile.unit
          font.pixelSize: Style.font.caption
          color: Util.alpha(Commons.Color.popups.text, 0.55)
          anchors.baseline: parent.children[0].baseline
        }
      }

      Label {
        visible: tile.sub !== ""
        width: parent.width
        elide: Text.ElideRight
        text: tile.sub
        font.pixelSize: Math.max(10, Style.font.caption - 0.5)
        color: Util.alpha(Commons.Color.popups.text, 0.62)
      }

      Label {
        visible: tile.sub2 !== ""
        width: parent.width
        elide: Text.ElideRight
        text: tile.sub2
        font.pixelSize: Math.max(9.5, Style.font.caption - 1.5)
        color: Util.alpha(Commons.Color.popups.text, 0.42)
      }
    }

    // Micro live telemetry bar pinned cleanly to bottom of every tile
    Rectangle {
      anchors.left: parent.left
      anchors.right: parent.right
      anchors.bottom: parent.bottom
      anchors.leftMargin: Style.spaceReal(11)
      anchors.rightMargin: Style.spaceReal(11)
      anchors.bottomMargin: Style.spaceReal(8)
      height: Style.spaceReal(3)
      radius: height / 2
      color: Util.alpha(Commons.Color.popups.text, 0.08)
      Rectangle {
        height: parent.height
        radius: parent.radius
        width: parent.width * Math.max(0.05, Math.min(1, tile.ratio))
        color: tile.barColor
        Behavior on width { NumberAnimation { duration: Style.duration(220); easing.type: Easing.OutCubic } }
      }
    }
  }

  component SegmentedControl: Rectangle {
    id: seg
    property var items: []
    property string currentKey: ""
    property color activeTint: Util.alpha(Commons.Color.popups.text, 0.14)
    signal chosen(string key)

    radius: Math.max(7, Style.cornerRadius + 1)
    color: Util.alpha(Commons.Color.popups.text, 0.05)
    height: Style.spaceReal(32)

    Row {
      anchors.fill: parent
      anchors.margins: Style.spaceReal(3)
      spacing: Style.spaceReal(2)
      Repeater {
        model: seg.items
        Rectangle {
          required property var modelData
          readonly property bool isOn: modelData.key === seg.currentKey
          width: (parent.width - parent.spacing * (seg.items.length - 1)) / Math.max(1, seg.items.length)
          height: parent.height
          radius: Math.max(5, seg.radius - 2)
          color: isOn ? seg.activeTint : (segMouse.containsMouse ? Util.alpha(Commons.Color.popups.text, 0.07) : "transparent")
          Behavior on color { ColorAnimation { duration: Style.duration(110); easing.type: Easing.OutCubic } }

          Label {
            anchors.centerIn: parent
            text: modelData.label
            font.pixelSize: Style.font.caption
            font.weight: parent.isOn ? Font.DemiBold : Font.Normal
            color: parent.isOn ? Commons.Color.popups.text : Util.alpha(Commons.Color.popups.text, 0.65)
          }

          MouseArea {
            id: segMouse
            anchors.fill: parent
            hoverEnabled: true
            cursorShape: Qt.PointingHandCursor
            onClicked: seg.chosen(modelData.key)
          }
        }
      }
    }
  }

  component QuickTile: Rectangle {
    id: qt
    property string icon: ""
    property string label: ""
    property string sub: ""
    property bool active: false
    property color activeColor: Commons.Color.accent
    signal toggled()

    radius: Math.max(9, Style.cornerRadius + 2)
    color: active
           ? Util.alpha(activeColor, qtMouse.containsMouse ? 0.24 : 0.17)
           : Util.alpha(Commons.Color.popups.text, qtMouse.containsMouse ? 0.09 : 0.048)
    border.width: 1
    border.color: active ? Util.alpha(activeColor, 0.5) : Util.alpha(Commons.Color.popups.text, 0.07)
    implicitHeight: Style.spaceReal(50)
    Behavior on color { ColorAnimation { duration: Style.duration(110); easing.type: Easing.OutCubic } }

    Row {
      anchors.fill: parent
      anchors.leftMargin: Style.spaceReal(10)
      anchors.rightMargin: Style.spaceReal(10)
      spacing: Style.spaceReal(9)

      Rectangle {
        width: Style.spaceReal(30); height: width; radius: width / 2
        anchors.verticalCenter: parent.verticalCenter
        color: qt.active ? Util.alpha(qt.activeColor, 0.26) : Util.alpha(Commons.Color.popups.text, 0.08)
        Label {
          anchors.centerIn: parent
          text: qt.icon
          font.pixelSize: Style.font.body
          color: qt.active ? qt.activeColor : Util.alpha(Commons.Color.popups.text, 0.72)
        }
      }

      Column {
        anchors.verticalCenter: parent.verticalCenter
        width: parent.width - Style.spaceReal(40)
        spacing: Style.spaceReal(1)
        Label {
          width: parent.width
          elide: Text.ElideRight
          text: qt.label
          font.pixelSize: Style.font.caption
          font.weight: qt.active ? Font.DemiBold : Font.Normal
        }
        Label {
          visible: qt.sub !== ""
          width: parent.width
          elide: Text.ElideRight
          text: qt.sub
          font.pixelSize: Math.max(10, Style.font.caption - 1)
          color: qt.active ? qt.activeColor : Util.alpha(Commons.Color.popups.text, 0.5)
        }
      }
    }

    MouseArea {
      id: qtMouse
      anchors.fill: parent
      hoverEnabled: true
      cursorShape: Qt.PointingHandCursor
      onClicked: qt.toggled()
    }
  }

  component DragSlider: Item {
    id: sl
    property real value: 0
    property real minVal: 0
    property real maxVal: 100
    property real step: 1
    property bool centered: false
    property bool warmTrack: false
    property bool muted: false
    signal moved(real newVal)

    readonly property real norm: Math.max(0, Math.min(1, (value - minVal) / Math.max(0.0001, maxVal - minVal)))
    readonly property real zeroNorm: Math.max(0, Math.min(1, (0 - minVal) / Math.max(0.0001, maxVal - minVal)))
    implicitHeight: Style.spaceReal(24)

    Rectangle {
      id: track
      anchors.left: parent.left
      anchors.right: parent.right
      anchors.verticalCenter: parent.verticalCenter
      height: Style.spaceReal(6)
      radius: height / 2
      color: Util.alpha(Commons.Color.popups.text, 0.12)

      gradient: sl.warmTrack ? warmGrad : null
      Gradient {
        id: warmGrad
        orientation: Gradient.Horizontal
        GradientStop { position: 0.0; color: "#ff9538" }
        GradientStop { position: 0.55; color: "#ffd9a8" }
        GradientStop { position: 1.0; color: "#eef4ff" }
      }

      // Standard fill
      Rectangle {
        visible: !sl.centered && !sl.warmTrack
        height: parent.height
        radius: parent.radius
        width: parent.width * sl.norm
        color: sl.muted ? Util.alpha(Commons.Color.popups.text, 0.25) : Commons.Color.accent
      }

      // Centered bipolar fill
      Rectangle {
        visible: sl.centered
        height: parent.height
        radius: parent.radius
        x: Math.min(sl.zeroNorm, sl.norm) * parent.width
        width: Math.abs(sl.norm - sl.zeroNorm) * parent.width
        color: Commons.Color.accent
      }

      // Zero center tick
      Rectangle {
        visible: sl.centered
        width: 2; height: Style.spaceReal(10); radius: 1
        anchors.verticalCenter: parent.verticalCenter
        x: sl.zeroNorm * parent.width - 1
        color: Util.alpha(Commons.Color.popups.text, 0.35)
      }
    }

    Rectangle {
      id: thumb
      width: Style.spaceReal(14); height: width; radius: width / 2
      anchors.verticalCenter: parent.verticalCenter
      x: Math.max(0, Math.min(parent.width - width, sl.norm * parent.width - width / 2))
      color: Commons.Color.popups.text
      border.width: 2
      border.color: sl.muted ? Util.alpha(Commons.Color.popups.text, 0.4) : (sl.warmTrack ? "#ff9f0a" : Commons.Color.accent)
      scale: slMouse.pressed ? 1.15 : (slMouse.containsMouse ? 1.08 : 1.0)
      Behavior on scale { NumberAnimation { duration: Style.duration(100); easing.type: Easing.OutCubic } }
    }

    MouseArea {
      id: slMouse
      anchors.fill: parent
      hoverEnabled: true
      cursorShape: Qt.PointingHandCursor
      function pick(mx) {
        var f = Math.max(0, Math.min(1, mx / Math.max(1, width)))
        var raw = sl.minVal + f * (sl.maxVal - sl.minVal)
        var snapped = Math.round(raw / sl.step) * sl.step
        snapped = Math.max(sl.minVal, Math.min(sl.maxVal, Math.round(snapped * 100) / 100))
        if (Math.abs(snapped - sl.value) >= sl.step * 0.4) sl.moved(snapped)
      }
      onPressed: function (m) { pick(m.x) }
      onPositionChanged: function (m) { if (pressed) pick(m.x) }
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
    contentWidth: popup.fittedContentWidth(Style.space(528))
    contentHeight: popup.fittedContentHeight(panel.implicitHeight)

    PanelKeyCatcher {
      id: keyCatcher
      anchors.fill: parent
      onMoveRequested: function (dx, dy) {
        if (dx !== 0) root.stepView(dx)
        if (dy !== 0) root.scrollBy(dy)
      }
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

        Column {
          id: panel
          width: panelFlick.width
          spacing: Style.spaceReal(12)

          // ---- Flagship Hero Header + 4-Tab Switcher ----
          Column {
            width: parent.width
            spacing: Style.spaceReal(9)

            Item {
              width: parent.width
              height: Math.max(heroLeft.implicitHeight, acBadge.height)

              Row {
                id: heroLeft
                spacing: Style.spaceReal(9)
                anchors.verticalCenter: parent.verticalCenter
                Rectangle {
                  width: Style.spaceReal(34); height: width; radius: Math.max(8, Style.cornerRadius)
                  color: Util.alpha(root.accent, 0.18)
                  border.width: 1
                  border.color: Util.alpha(root.accent, 0.4)
                  anchors.verticalCenter: parent.verticalCenter
                  Label {
                    anchors.centerIn: parent
                    text: "\u{F0322}"
                    font.pixelSize: Style.font.heading
                    color: root.accent
                  }
                }
                Column {
                  anchors.verticalCenter: parent.verticalCenter
                  spacing: Style.spaceReal(1)
                  Label {
                    text: strings.t("title")
                    font.pixelSize: Style.font.title
                    font.weight: Font.Bold
                  }
                  Label {
                    text: strings.t("subtitle")
                    font.pixelSize: Math.max(10, Style.font.caption - 0.5)
                    color: Util.alpha(root.ink, 0.52)
                  }
                }
              }

              // Live AC / Charging / Battery pill
              Rectangle {
                id: acBadge
                anchors.right: parent.right
                anchors.verticalCenter: parent.verticalCenter
                height: Style.spaceReal(26)
                width: acRow.implicitWidth + Style.spaceReal(16)
                radius: height / 2
                color: root.info.ac ? Util.alpha(root.okColor, 0.14) : Util.alpha(root.ink, 0.08)
                border.width: 1
                border.color: root.info.ac ? Util.alpha(root.okColor, 0.35) : Util.alpha(root.ink, 0.1)
                Row {
                  id: acRow
                  anchors.centerIn: parent
                  spacing: Style.spaceReal(5)
                  Rectangle {
                    width: Style.spaceReal(6); height: width; radius: width / 2
                    anchors.verticalCenter: parent.verticalCenter
                    color: root.info.ac ? root.okColor : root.warnColor
                  }
                  Label {
                    font.pixelSize: Style.font.caption
                    font.weight: Font.DemiBold
                    color: root.info.ac ? root.okColor : root.ink
                    text: {
                      var pct = root.info.bat_pct !== null ? Commons.I18n.formatNumber(root.info.bat_pct, 0) : "--"
                      if (root.info.bat_status === "Charging") return strings.t("hero.charging").arg(pct)
                      if (root.info.ac) return strings.t("hero.ac").arg(pct)
                      return strings.t("hero.battery").arg(pct)
                    }
                  }
                }
              }
            }

            // Full-width 4-tab flagship navigation bar
            Rectangle {
              width: parent.width
              height: Style.spaceReal(34)
              radius: Math.max(8, Style.cornerRadius + 1)
              color: Util.alpha(root.ink, 0.055)
              Row {
                anchors.fill: parent
                anchors.margins: Style.spaceReal(3)
                spacing: Style.spaceReal(3)
                Repeater {
                  model: [
                    { key: "overview", icon: "\u{F056E}", label: strings.t("tab.overview") },
                    { key: "audio",    icon: "\u{F057E}", label: strings.t("tab.audio") },
                    { key: "display",  icon: "\u{F0379}", label: strings.t("tab.display") },
                    { key: "hardware", icon: "\u{F035B}", label: strings.t("tab.hardware") }
                  ]
                  Rectangle {
                    required property var modelData
                    readonly property bool active: root.view === modelData.key
                    width: (parent.width - parent.spacing * 3) / 4
                    height: parent.height
                    radius: Math.max(6, Style.cornerRadius)
                    color: active ? Util.alpha(root.ink, 0.14) : (tabMouse.containsMouse ? Util.alpha(root.ink, 0.06) : "transparent")
                    Behavior on color { ColorAnimation { duration: Style.duration(110); easing.type: Easing.OutCubic } }
                    Row {
                      anchors.centerIn: parent
                      spacing: Style.spaceReal(6)
                      Label {
                        text: modelData.icon
                        font.pixelSize: Style.font.caption
                        color: parent.parent.active ? root.accent : Util.alpha(root.ink, 0.5)
                        anchors.verticalCenter: parent.verticalCenter
                      }
                      Label {
                        text: modelData.label
                        font.pixelSize: Style.font.caption
                        font.weight: parent.parent.active ? Font.DemiBold : Font.Normal
                        color: parent.parent.active ? root.ink : Util.alpha(root.ink, 0.6)
                        anchors.verticalCenter: parent.verticalCenter
                      }
                    }
                    MouseArea {
                      id: tabMouse
                      anchors.fill: parent
                      hoverEnabled: true
                      cursorShape: Qt.PointingHandCursor
                      onClicked: root.view = modelData.key
                    }
                  }
                }
              }
            }
          }

          // ================================================== TAB 1: OVERVIEW
          Column {
            visible: root.view === "overview"
            width: parent.width
            spacing: Style.spaceReal(11)

            // 4-Tile Live Telemetry Strip with colored micro-bars
            Row {
              width: parent.width
              spacing: Style.spaceReal(8)
              readonly property real tw: (width - spacing * 3) / 4

              StatTile {
                width: parent.tw
                label: strings.t("stat.cpu")
                barColor: root.info.cpu_temp === null ? root.okColor
                          : (root.info.cpu_temp >= 82 ? root.hotColor : root.info.cpu_temp >= 65 ? root.warnColor : root.okColor)
                value: root.info.cpu_temp !== null ? Commons.I18n.formatNumber(root.info.cpu_temp, 0) : "--"
                unit: "°C"
                sub: root.info.cpu_ghz !== null ? Commons.I18n.formatNumber(root.info.cpu_ghz, 1) + " GHz" : ""
                ratio: root.info.cpu_temp !== null ? (root.info.cpu_temp - 25) / 75 : 0.2
              }
              StatTile {
                width: parent.tw
                label: strings.t("stat.gpu")
                barColor: root.coolColor
                value: root.info.gpu_mhz !== null ? Commons.I18n.formatNumber(root.info.gpu_mhz, 0) : "--"
                unit: "MHz"
                sub: "Arc 140T"
                ratio: root.info.gpu_mhz !== null ? root.info.gpu_mhz / Math.max(1000, root.info.gpu_max_mhz || 2250) : 0.1
              }
              StatTile {
                width: parent.tw
                label: strings.t("stat.power")
                barColor: root.accent
                readonly property var shownW: (root.info.psys_w !== null && root.info.psys_w !== undefined) ? root.info.psys_w : root.info.power_w
                value: shownW !== null ? Commons.I18n.formatNumber(shownW, shownW < 10 ? 1 : 0) : "--"
                unit: "W"
                sub: root.info.charge_w > 2
                     ? strings.t("stat.chargingW").arg(Commons.I18n.formatNumber(root.info.charge_w, 0))
                     : (root.info.ac ? "AC" : strings.t("stat.onBat"))
                ratio: shownW !== null ? shownW / 65 : 0.15
              }
              StatTile {
                width: parent.tw
                label: strings.t("stat.ram")
                barColor: (root.info.ram_pct || 0) >= 85 ? root.warnColor : root.okColor
                value: root.info.ram_used_gb !== null ? Commons.I18n.formatNumber(root.info.ram_used_gb, 1) : "--"
                unit: "GB"
                sub: root.info.ram_free_gb !== null
                     ? strings.t("stat.ramSub").arg(Commons.I18n.formatNumber(root.info.ram_free_gb, 1))
                     : ""
                sub2: root.info.ram_pct !== null ? Commons.I18n.formatNumber(root.info.ram_pct, 0) + " %" : ""
                ratio: (root.info.ram_pct || 0) / 100
              }
            }

            // Xiaomi-Style Visual Performance Mode Cards
            BentoCard {
              width: parent.width
              height: perfCol.implicitHeight + Style.spaceReal(20)
              Column {
                id: perfCol
                x: Style.spaceReal(12); y: Style.spaceReal(10)
                width: parent.width - Style.spaceReal(24)
                spacing: Style.spaceReal(8)
                Item {
                  width: parent.width; height: pTitle.implicitHeight
                  SectionTitle { id: pTitle; text: strings.t("sec.perf") }
                  Label {
                    anchors.right: parent.right
                    font.pixelSize: Style.font.caption
                    color: Util.alpha(root.ink, 0.6)
                    text: root.perfLabel(root.info.perf) + (root.info.pl1_w ? " · " + strings.t("perf.pl1").arg(Commons.I18n.formatNumber(root.info.pl1_w, 0)) : "")
                  }
                }
                Row {
                  width: parent.width
                  spacing: Style.spaceReal(8)
                  readonly property real pw: (width - spacing * 2) / 3
                  Repeater {
                    model: [
                      { key: "balanced", icon: "\u{F032A}", label: strings.t("perf.balanced"), desc: strings.t("perf.balancedDesc"), col: root.okColor },
                      { key: "turbo",    icon: "\u{F04C5}", label: strings.t("perf.turbo"),    desc: strings.t("perf.turboDesc"),    col: root.accent },
                      { key: "extreme",  icon: "\u{F0238}", label: strings.t("perf.extreme"),  desc: strings.t("perf.extremeDesc"),  col: root.hotColor }
                    ]
                    Rectangle {
                      required property var modelData
                      readonly property bool active: root.info.perf_ui === modelData.key
                      readonly property bool unavailable: !root.info.has_driver || (modelData.key === "extreme" && !root.info.high_ac)
                      width: parent.pw
                      height: Style.spaceReal(52)
                      radius: Math.max(8, Style.cornerRadius + 1)
                      opacity: unavailable ? 0.45 : 1.0
                      color: active ? Util.alpha(modelData.col, 0.18) : Util.alpha(root.ink, (!unavailable && pmMouse.containsMouse) ? 0.08 : 0.04)
                      border.width: 1
                      border.color: active ? Util.alpha(modelData.col, 0.55) : Util.alpha(root.ink, 0.06)
                      Behavior on color { ColorAnimation { duration: Style.duration(110); easing.type: Easing.OutCubic } }

                      Row {
                        anchors.fill: parent
                        anchors.leftMargin: Style.spaceReal(10)
                        anchors.rightMargin: Style.spaceReal(8)
                        spacing: Style.spaceReal(8)
                        Rectangle {
                          width: Style.spaceReal(28); height: width; radius: width / 2
                          anchors.verticalCenter: parent.verticalCenter
                          color: parent.parent.active ? Util.alpha(modelData.col, 0.25) : Util.alpha(root.ink, 0.08)
                          Label {
                            anchors.centerIn: parent
                            text: modelData.icon
                            font.pixelSize: Style.font.body
                            color: parent.parent.parent.active ? modelData.col : Util.alpha(root.ink, 0.65)
                          }
                        }
                        Column {
                          anchors.verticalCenter: parent.verticalCenter
                          spacing: Style.spaceReal(1)
                          Label {
                            text: modelData.label
                            font.pixelSize: Style.font.caption
                            font.weight: parent.parent.parent.active ? Font.Bold : Font.DemiBold
                          }
                          Label {
                            text: modelData.desc
                            font.pixelSize: Math.max(10, Style.font.caption - 1)
                            color: parent.parent.parent.active ? modelData.col : Util.alpha(root.ink, 0.5)
                          }
                        }
                      }

                      MouseArea {
                        id: pmMouse
                        anchors.fill: parent
                        hoverEnabled: !parent.unavailable
                        cursorShape: parent.unavailable ? Qt.ArrowCursor : Qt.PointingHandCursor
                        onClicked: {
                          if (!parent.unavailable)
                            root.runAction(["perf", modelData.key], { perf: modelData.key, perf_ui: modelData.key })
                        }
                      }
                    }
                  }
                }
              }
            }

            // Live-Synced Display & Audio Control Center Card (0 ms keyboard sync!)
            BentoCard {
              width: parent.width
              height: mediaCol.implicitHeight + Style.spaceReal(20)
              Column {
                id: mediaCol
                x: Style.spaceReal(12); y: Style.spaceReal(10)
                width: parent.width - Style.spaceReal(24)
                spacing: Style.spaceReal(9)

                SectionTitle { text: strings.t("sec.controls") }

                // Brightness row (synced live with Fn brightness keys)
                Row {
                  width: parent.width
                  spacing: Style.spaceReal(10)
                  Rectangle {
                    width: Style.spaceReal(30); height: width; radius: width / 2
                    anchors.verticalCenter: parent.verticalCenter
                    color: Util.alpha(root.accent, 0.16)
                    Label {
                      anchors.centerIn: parent
                      text: "\u{F00E0}"
                      font.pixelSize: Style.font.body
                      color: root.accent
                    }
                  }
                  Column {
                    width: parent.width - Style.spaceReal(40)
                    spacing: Style.spaceReal(1)
                    Item {
                      width: parent.width; height: ovBlLbl.implicitHeight
                      Label { id: ovBlLbl; font.pixelSize: Style.font.caption; color: Util.alpha(root.ink, 0.7); text: strings.t("sec.brightness") }
                      Label {
                        anchors.right: parent.right
                        font.pixelSize: Style.font.caption
                        font.weight: Font.DemiBold
                        text: strings.t("disp.nits")
                          .arg(Commons.I18n.formatNumber(root.shownBrightnessPct, 0))
                          .arg(Commons.I18n.formatNumber(root.shownBrightnessNits, 0))
                      }
                    }
                    DragSlider {
                      width: parent.width
                      minVal: 4; maxVal: 100; step: 2
                      value: root.shownBrightnessPct
                      onMoved: function (p) {
                        root.liveBrightnessPct = p
                        root.liveBrightnessNits = Math.round(p / 100 * 497)
                        root.runAction(["brightness", String(p)], { brightness_pct: p, brightness_nits: root.liveBrightnessNits })
                      }
                    }
                  }
                }

                // Speaker Volume + 0ms Keyboard-Synced Mute Button
                Row {
                  width: parent.width
                  spacing: Style.spaceReal(10)
                  Rectangle {
                    width: Style.spaceReal(30); height: width; radius: width / 2
                    anchors.verticalCenter: parent.verticalCenter
                    color: root.liveSpeakerMuted ? Util.alpha(root.hotColor, 0.22) : Util.alpha(root.accent, spkMuteM.containsMouse ? 0.28 : 0.16)
                    border.width: root.liveSpeakerMuted ? 1 : 0
                    border.color: Util.alpha(root.hotColor, 0.55)
                    Label {
                      anchors.centerIn: parent
                      text: root.liveSpeakerMuted ? "\u{F075F}" : (root.liveVolumePct < 35 ? "\u{F057F}" : "\u{F057E}")
                      font.pixelSize: Style.font.body
                      color: root.liveSpeakerMuted ? root.hotColor : root.accent
                    }
                    MouseArea {
                      id: spkMuteM
                      anchors.fill: parent
                      hoverEnabled: true
                      cursorShape: Qt.PointingHandCursor
                      onClicked: root.toggleSpeakerMute()
                    }
                  }
                  Column {
                    width: parent.width - Style.spaceReal(40)
                    spacing: Style.spaceReal(1)
                    Item {
                      width: parent.width; height: ovVolLbl.implicitHeight
                      Label { id: ovVolLbl; font.pixelSize: Style.font.caption; color: Util.alpha(root.ink, 0.7); text: strings.t("audio.volume") }
                      Label {
                        anchors.right: parent.right
                        font.pixelSize: Style.font.caption
                        font.weight: Font.DemiBold
                        color: root.liveSpeakerMuted ? root.hotColor : root.ink
                        text: root.liveSpeakerMuted ? strings.t("audio.muted") : Commons.I18n.formatNumber(root.liveVolumePct, 0) + " %"
                      }
                    }
                    DragSlider {
                      width: parent.width
                      minVal: 0; maxVal: 100; step: 2
                      value: root.liveVolumePct
                      muted: root.liveSpeakerMuted
                      onMoved: function (p) { root.setSpeakerVolume(p) }
                    }
                  }
                }

                // Microphone + 0ms Keyboard-Synced Mic-Mute LED Button + Live Peak Bar (entire row clickable!)
                Rectangle {
                  width: parent.width
                  height: Style.spaceReal(38)
                  radius: Math.max(8, Style.cornerRadius)
                  color: micRowM.containsMouse ? Util.alpha(root.ink, 0.06) : "transparent"
                  Behavior on color { ColorAnimation { duration: Style.duration(100); easing.type: Easing.OutCubic } }

                  Row {
                    anchors.fill: parent
                    anchors.leftMargin: 0
                    anchors.rightMargin: Style.spaceReal(4)
                    spacing: Style.spaceReal(10)
                    Rectangle {
                      width: Style.spaceReal(30); height: width; radius: width / 2
                      anchors.verticalCenter: parent.verticalCenter
                      color: root.liveMicMuted ? Util.alpha(root.hotColor, 0.22) : Util.alpha(root.okColor, micRowM.containsMouse ? 0.28 : 0.16)
                      border.width: root.liveMicMuted ? 1 : 0
                      border.color: Util.alpha(root.hotColor, 0.55)
                      Label {
                        anchors.centerIn: parent
                        text: root.liveMicMuted ? "\u{F036D}" : "\u{F036C}"
                        font.pixelSize: Style.font.body
                        color: root.liveMicMuted ? root.hotColor : root.okColor
                      }
                    }
                    Column {
                      width: parent.width - Style.spaceReal(44)
                      anchors.verticalCenter: parent.verticalCenter
                      spacing: Style.spaceReal(4)
                      Item {
                        width: parent.width; height: ovMicLbl.implicitHeight
                        Label { id: ovMicLbl; font.pixelSize: Style.font.caption; color: Util.alpha(root.ink, 0.7); text: strings.t("audio.mic") }
                        Label {
                          anchors.right: parent.right
                          font.pixelSize: Style.font.caption
                          font.weight: Font.DemiBold
                          color: root.liveMicMuted ? root.hotColor : root.okColor
                          text: root.liveMicMuted ? strings.t("audio.micMuted") : strings.t("audio.micLive")
                        }
                      }
                      // Live mic peak level bar
                      Rectangle {
                        width: parent.width
                        height: Style.spaceReal(5)
                        radius: height / 2
                        color: Util.alpha(root.ink, 0.1)
                        Rectangle {
                          height: parent.height
                          radius: parent.radius
                          width: root.liveMicMuted ? 0 : parent.width * Math.max(0.03, Math.min(1, micPeak.peak * 1.4))
                          color: root.okColor
                          Behavior on width { NumberAnimation { duration: Style.duration(60); easing.type: Easing.OutCubic } }
                        }
                      }
                    }
                  }
                  MouseArea {
                    id: micRowM
                    anchors.fill: parent
                    hoverEnabled: true
                    cursorShape: Qt.PointingHandCursor
                    onClicked: root.toggleMicMute()
                  }
                }
              }
            }

            // 2x3 Flagship Quick-Toggle Bento Grid
            Column {
              width: parent.width
              spacing: Style.spaceReal(6)
              SectionTitle { text: strings.t("sec.quick") }
              Grid {
                width: parent.width
                columns: 3
                columnSpacing: Style.spaceReal(8)
                rowSpacing: Style.spaceReal(8)
                readonly property real cw: (width - columnSpacing * 2) / 3

                QuickTile {
                  width: parent.cw
                  icon: "\u{F057E}"
                  label: strings.t("audio.dolbyTitle")
                  sub: strings.t("audio." + (root.info.audio_mode || "off"))
                  active: root.info.audio_mode !== "off"
                  onToggled: {
                    var target = root.info.audio_mode === "off" ? (root.lastAudioMode || "dynamic") : "off"
                    root.runAction(["audio", target], { audio_mode: target })
                  }
                }
                QuickTile {
                  width: parent.cw
                  icon: "\u{F00DE}"
                  label: strings.t("amb.auto")
                  sub: root.info.lux !== null ? Commons.I18n.formatNumber(Math.round(root.info.lux), 0) + " lx" : strings.t(root.info.auto_brightness ? "amb.on" : "amb.off")
                  active: root.info.auto_brightness
                  onToggled: {
                    var v = !root.info.auto_brightness
                    root.runAction(["ambient", "auto_brightness", v ? "1" : "0"], { auto_brightness: v })
                  }
                }
                QuickTile {
                  width: parent.cw
                  icon: "\u{F0599}"
                  label: strings.t("amb.trueTone")
                  sub: root.info.true_tone && root.info.applied_k
                       ? Commons.I18n.formatNumber(root.info.applied_k, 0) + " K"
                       : (root.info.kelvin ? Commons.I18n.formatNumber(root.info.kelvin, 0) + " K" : strings.t("amb.off"))
                  active: root.info.true_tone
                  onToggled: {
                    var v = !root.info.true_tone
                    root.runAction(["ambient", "true_tone", v ? "1" : "0"], { true_tone: v, manual_temp: v ? 0 : root.info.manual_temp })
                  }
                }
                QuickTile {
                  width: parent.cw
                  icon: "\u{F0594}"
                  label: strings.t("amb.eyeCare")
                  sub: root.info.eye_care ? "4000 K" : strings.t("amb.off")
                  active: root.info.eye_care
                  onToggled: {
                    var v = !root.info.eye_care
                    root.runAction(["ambient", "eye_care", v ? "1" : "0"], { eye_care: v, manual_temp: v ? 0 : root.info.manual_temp })
                  }
                }
                QuickTile {
                  width: parent.cw
                  icon: "\u{F07F8}"
                  label: strings.t("amb.touchpad")
                  sub: strings.t(root.info.touchpad_on ? "amb.on" : "amb.off")
                  active: root.info.touchpad_on
                  onToggled: {
                    var v = !root.info.touchpad_on
                    root.runAction(["touchpad", v ? "1" : "0"], { touchpad_on: v })
                  }
                }
                QuickTile {
                  width: parent.cw
                  icon: "\u{F0176}"
                  label: strings.t("amb.stayAwake")
                  sub: strings.t(root.info.stay_awake ? "amb.on" : "amb.off")
                  active: root.info.stay_awake
                  onToggled: {
                    var v = !root.info.stay_awake
                    root.runAction(["stay-awake", v ? "1" : "0"], { stay_awake: v })
                  }
                }
              }
            }
          }

          // ===================================================== TAB 2: AUDIO
          Column {
            visible: root.view === "audio"
            width: parent.width
            spacing: Style.spaceReal(11)

            // Live Output Device Switcher Card (when multiple sinks or always clean pill)
            BentoCard {
              width: parent.width
              visible: root.pwOutputDevices.length > 0
              height: devCol.implicitHeight + Style.spaceReal(18)
              Column {
                id: devCol
                x: Style.spaceReal(12); y: Style.spaceReal(9)
                width: parent.width - Style.spaceReal(24)
                spacing: Style.spaceReal(7)
                SectionTitle { text: strings.t("sec.output") }
                Flow {
                  width: parent.width
                  spacing: Style.spaceReal(6)
                  Repeater {
                    model: root.pwOutputDevices
                    Rectangle {
                      required property var modelData
                      readonly property bool isCur: root.pwDefaultSink && String(root.pwDefaultSink.name || "") === String(modelData.name || "")
                      height: Style.spaceReal(30)
                      width: devRow.implicitWidth + Style.spaceReal(18)
                      radius: Math.max(7, Style.cornerRadius)
                      color: isCur ? Util.alpha(root.accent, 0.2) : Util.alpha(root.ink, devM.containsMouse ? 0.1 : 0.05)
                      border.width: 1
                      border.color: isCur ? Util.alpha(root.accent, 0.5) : Util.alpha(root.ink, 0.07)
                      Row {
                        id: devRow
                        anchors.centerIn: parent
                        spacing: Style.spaceReal(6)
                        Label {
                          text: root.sinkIcon(modelData)
                          font.pixelSize: Style.font.caption
                          color: parent.parent.isCur ? root.accent : Util.alpha(root.ink, 0.65)
                        }
                        Label {
                          text: root.sinkLabel(modelData)
                          font.pixelSize: Style.font.caption
                          font.weight: parent.parent.isCur ? Font.DemiBold : Font.Normal
                        }
                      }
                      MouseArea {
                        id: devM
                        anchors.fill: parent
                        hoverEnabled: true
                        cursorShape: Qt.PointingHandCursor
                        onClicked: root.selectOutputSink(modelData)
                      }
                    }
                  }
                }
              }
            }

            // Dolby Speaker Profile + 20-Band Live Curve Card
            BentoCard {
              width: parent.width
              height: dolbyCol.implicitHeight + Style.spaceReal(20)
              Column {
                id: dolbyCol
                x: Style.spaceReal(12); y: Style.spaceReal(10)
                width: parent.width - Style.spaceReal(24)
                spacing: Style.spaceReal(9)

                Item {
                  width: parent.width; height: aTitle.implicitHeight
                  SectionTitle { id: aTitle; text: strings.t("sec.audio") }
                  Label {
                    anchors.right: parent.right
                    font.pixelSize: Style.font.caption
                    color: root.liveOnSpeakers ? Util.alpha(root.ink, 0.58) : root.accent
                    text: root.liveOnSpeakers ? strings.t("audio.speakers") : strings.t("audio.external")
                  }
                }

                SegmentedControl {
                  width: parent.width
                  currentKey: root.info.audio_mode
                  activeTint: root.info.audio_mode !== "off" ? Util.alpha(root.accent, 0.24) : Util.alpha(root.ink, 0.14)
                  items: [
                    { key: "dynamic", label: strings.t("audio.dynamic") },
                    { key: "music",   label: strings.t("audio.music") },
                    { key: "movie",   label: strings.t("audio.movie") },
                    { key: "voice",   label: strings.t("audio.voice") },
                    { key: "off",     label: strings.t("audio.off") }
                  ]
                  onChosen: function (k) { root.runAction(["audio", k], { audio_mode: k }) }
                }

                // 20-band live frequency response graph
                Item {
                  width: parent.width
                  height: Style.spaceReal(104)

                  Canvas {
                    id: eqCanvas
                    anchors.left: parent.left
                    anchors.right: parent.right
                    anchors.top: parent.top
                    anchors.bottom: parent.bottom
                    anchors.bottomMargin: Style.spaceReal(16)
                    anchors.rightMargin: Style.spaceReal(28)
                    property var pts: root.liveCurve
                    property bool active: root.info.audio_mode !== "off"
                    onPtsChanged: requestPaint()
                    onActiveChanged: requestPaint()
                    onWidthChanged: requestPaint()
                    onPaint: {
                      var ctx = getContext("2d")
                      ctx.reset()
                      var w = width, h = height, p = pts
                      if (!p || p.length < 2) return
                      function yOf(db) { return h - ((Math.max(-5, Math.min(13, db)) + 5) / 18) * h }
                      var grid = [9, 0, -3]
                      for (var g = 0; g < grid.length; g++) {
                        var gy = Math.round(yOf(grid[g])) + 0.5
                        ctx.strokeStyle = Qt.rgba(root.ink.r, root.ink.g, root.ink.b, grid[g] === 0 ? 0.18 : 0.08)
                        ctx.lineWidth = 1
                        ctx.beginPath(); ctx.moveTo(0, gy); ctx.lineTo(w, gy); ctx.stroke()
                      }
                      var sx = Math.round(6 / (p.length - 1) * w) + 0.5
                      ctx.save()
                      ctx.setLineDash([3, 3])
                      ctx.strokeStyle = Qt.rgba(root.ink.r, root.ink.g, root.ink.b, 0.2)
                      ctx.beginPath(); ctx.moveTo(sx, 0); ctx.lineTo(sx, h); ctx.stroke()
                      ctx.restore()

                      var y0 = yOf(0)
                      ctx.beginPath()
                      for (var i = 0; i < p.length; i++) {
                        var x = i / (p.length - 1) * w
                        var y = yOf(p[i])
                        if (i === 0) ctx.moveTo(x, y)
                        else {
                          var px = (i - 1) / (p.length - 1) * w
                          var py = yOf(p[i - 1])
                          var cx = (px + x) / 2
                          ctx.bezierCurveTo(cx, py, cx, y, x, y)
                        }
                      }
                      ctx.strokeStyle = active ? root.accent : Qt.rgba(root.ink.r, root.ink.g, root.ink.b, 0.35)
                      ctx.lineWidth = 2.0
                      ctx.stroke()

                      if (active) {
                        ctx.lineTo(w, y0); ctx.lineTo(0, y0); ctx.closePath()
                        var grad = ctx.createLinearGradient(0, 0, 0, h)
                        grad.addColorStop(0, Qt.rgba(root.accent.r, root.accent.g, root.accent.b, 0.3))
                        grad.addColorStop(1, Qt.rgba(root.accent.r, root.accent.g, root.accent.b, 0.02))
                        ctx.fillStyle = grad
                        ctx.fill()
                      }
                    }
                  }

                  Repeater {
                    model: [{ db: 9, txt: "+9" }, { db: 0, txt: "0" }, { db: -3, txt: "−3" }]
                    Label {
                      required property var modelData
                      anchors.right: parent.right
                      y: (eqCanvas.height - ((modelData.db + 5) / 18) * eqCanvas.height) - height / 2
                      font.pixelSize: Math.max(10, Style.font.caption - 1)
                      color: Util.alpha(root.ink, 0.42)
                      text: modelData.txt
                    }
                  }

                  Item {
                    anchors.left: parent.left
                    anchors.right: parent.right
                    anchors.rightMargin: Style.spaceReal(28)
                    anchors.bottom: parent.bottom
                    height: Style.spaceReal(14)
                    Repeater {
                      model: [
                        { idx: 0,  txt: "50 Hz",  align: 0 },
                        { idx: 6,  txt: "850 Hz", align: 1 },
                        { idx: 11, txt: "3 kHz",  align: 1 },
                        { idx: 15, txt: "7 kHz",  align: 1 },
                        { idx: 19, txt: "20 kHz", align: 2 }
                      ]
                      Label {
                        required property var modelData
                        readonly property real px: modelData.idx / 19 * parent.width
                        x: modelData.align === 0 ? 0 : (modelData.align === 2 ? parent.width - width : px - width / 2)
                        font.pixelSize: Math.max(10, Style.font.caption - 1)
                        color: modelData.idx === 6 ? Util.alpha(root.ink, 0.65) : Util.alpha(root.ink, 0.42)
                        text: modelData.txt
                      }
                    }
                  }
                }
              }
            }

            // Live Bass / Clarity / Volmax Studio Tuning Card
            BentoCard {
              width: parent.width
              height: tuneCol.implicitHeight + Style.spaceReal(20)
              opacity: root.info.audio_mode === "off" ? 0.45 : 1.0
              enabled: root.info.audio_mode !== "off"
              Column {
                id: tuneCol
                x: Style.spaceReal(12); y: Style.spaceReal(10)
                width: parent.width - Style.spaceReal(24)
                spacing: Style.spaceReal(8)
                readonly property bool isCustom: Math.abs(root.info.bass_db || 0) > 0.05 || Math.abs(root.info.treble_db || 0) > 0.05 || (root.info.loudness || "normal") !== "normal"

                Item {
                  width: parent.width; height: tTitle.implicitHeight
                  SectionTitle { id: tTitle; text: strings.t("sec.tune") }
                  Label {
                    visible: tuneCol.isCustom
                    anchors.right: parent.right
                    font.pixelSize: Style.font.caption
                    color: root.accent
                    text: strings.t("audio.reset")
                    MouseArea {
                      anchors.fill: parent
                      cursorShape: Qt.PointingHandCursor
                      onClicked: root.runAction(["audio-reset"], { bass_db: 0, treble_db: 0, loudness: "normal" })
                    }
                  }
                }

                // Side-by-side Bass & Clarity bipolar sliders!
                Row {
                  width: parent.width
                  spacing: Style.spaceReal(14)
                  readonly property real hw: (width - spacing) / 2
                  Column {
                    width: parent.hw; spacing: Style.spaceReal(2)
                    Item {
                      width: parent.width; height: bLbl.implicitHeight
                      Label { id: bLbl; font.pixelSize: Style.font.caption; color: Util.alpha(root.ink, 0.7); text: strings.t("audio.bass") }
                      Label { anchors.right: parent.right; font.pixelSize: Style.font.caption; font.weight: Font.DemiBold; text: root.fmtDb(root.info.bass_db) }
                    }
                    DragSlider {
                      width: parent.width
                      minVal: -4; maxVal: 4; step: 0.5; centered: true
                      value: Number(root.info.bass_db || 0)
                      onMoved: function (v) {
                        root.runAction(["audio-tune", String(v), String(root.info.treble_db || 0), root.info.loudness || "normal"], { bass_db: v })
                      }
                    }
                  }
                  Column {
                    width: parent.hw; spacing: Style.spaceReal(2)
                    Item {
                      width: parent.width; height: cLbl.implicitHeight
                      Label { id: cLbl; font.pixelSize: Style.font.caption; color: Util.alpha(root.ink, 0.7); text: strings.t("audio.clarity") }
                      Label { anchors.right: parent.right; font.pixelSize: Style.font.caption; font.weight: Font.DemiBold; text: root.fmtDb(root.info.treble_db) }
                    }
                    DragSlider {
                      width: parent.width
                      minVal: -4; maxVal: 4; step: 0.5; centered: true
                      value: Number(root.info.treble_db || 0)
                      onMoved: function (v) {
                        root.runAction(["audio-tune", String(root.info.bass_db || 0), String(v), root.info.loudness || "normal"], { treble_db: v })
                      }
                    }
                  }
                }

                Column {
                  width: parent.width; spacing: Style.spaceReal(4)
                  Label { font.pixelSize: Style.font.caption; color: Util.alpha(root.ink, 0.7); text: strings.t("audio.loudness") }
                  SegmentedControl {
                    width: parent.width
                    currentKey: root.info.loudness || "normal"
                    activeTint: (root.info.loudness === "max") ? Util.alpha(root.accent, 0.24) : Util.alpha(root.ink, 0.14)
                    items: [
                      { key: "low",    label: strings.t("audio.loudLow") },
                      { key: "normal", label: strings.t("audio.loudNormal") },
                      { key: "max",    label: strings.t("audio.loudMax") }
                    ]
                    onChosen: function (k) {
                      root.runAction(["audio-tune", String(root.info.bass_db || 0), String(root.info.treble_db || 0), k], { loudness: k })
                    }
                  }
                }
              }
            }

            // Master Speaker Volume & Microphone Gain + 0ms Sync Mute Controls
            BentoCard {
              width: parent.width
              height: ioCol.implicitHeight + Style.spaceReal(20)
              Column {
                id: ioCol
                x: Style.spaceReal(12); y: Style.spaceReal(10)
                width: parent.width - Style.spaceReal(24)
                spacing: Style.spaceReal(10)

                SectionTitle { text: strings.t("sec.master") }

                Row {
                  width: parent.width
                  spacing: Style.spaceReal(10)
                  Rectangle {
                    width: Style.spaceReal(30); height: width; radius: width / 2
                    anchors.verticalCenter: parent.verticalCenter
                    color: root.liveSpeakerMuted ? Util.alpha(root.hotColor, 0.22) : Util.alpha(root.accent, aSpkM.containsMouse ? 0.28 : 0.16)
                    border.width: root.liveSpeakerMuted ? 1 : 0
                    border.color: Util.alpha(root.hotColor, 0.55)
                    Label {
                      anchors.centerIn: parent
                      text: root.liveSpeakerMuted ? "\u{F075F}" : "\u{F057E}"
                      font.pixelSize: Style.font.body
                      color: root.liveSpeakerMuted ? root.hotColor : root.accent
                    }
                    MouseArea {
                      id: aSpkM
                      anchors.fill: parent
                      hoverEnabled: true
                      cursorShape: Qt.PointingHandCursor
                      onClicked: root.toggleSpeakerMute()
                    }
                  }
                  Column {
                    width: parent.width - Style.spaceReal(40)
                    spacing: Style.spaceReal(1)
                    Item {
                      width: parent.width; height: vTitle.implicitHeight
                      Label { id: vTitle; font.pixelSize: Style.font.caption; color: Util.alpha(root.ink, 0.7); text: strings.t("audio.volume") }
                      Label {
                        anchors.right: parent.right
                        font.pixelSize: Style.font.caption
                        font.weight: Font.DemiBold
                        color: root.liveSpeakerMuted ? root.hotColor : root.ink
                        text: root.liveSpeakerMuted ? strings.t("audio.muted") : Commons.I18n.formatNumber(root.liveVolumePct, 0) + " %"
                      }
                    }
                    DragSlider {
                      width: parent.width
                      minVal: 0; maxVal: 100; step: 2
                      value: root.liveVolumePct
                      muted: root.liveSpeakerMuted
                      onMoved: function (p) { root.setSpeakerVolume(p) }
                    }
                  }
                }

                Row {
                  width: parent.width
                  spacing: Style.spaceReal(10)
                  Rectangle {
                    width: Style.spaceReal(30); height: width; radius: width / 2
                    anchors.verticalCenter: parent.verticalCenter
                    color: root.liveMicMuted ? Util.alpha(root.hotColor, 0.22) : Util.alpha(root.okColor, aMicM.containsMouse ? 0.28 : 0.16)
                    border.width: root.liveMicMuted ? 1 : 0
                    border.color: Util.alpha(root.hotColor, 0.55)
                    Label {
                      anchors.centerIn: parent
                      text: root.liveMicMuted ? "\u{F036D}" : "\u{F036C}"
                      font.pixelSize: Style.font.body
                      color: root.liveMicMuted ? root.hotColor : root.okColor
                    }
                    MouseArea {
                      id: aMicM
                      anchors.fill: parent
                      hoverEnabled: true
                      cursorShape: Qt.PointingHandCursor
                      onClicked: root.toggleMicMute()
                    }
                  }
                  Column {
                    width: parent.width - Style.spaceReal(40)
                    spacing: Style.spaceReal(1)
                    Item {
                      width: parent.width; height: mTitle.implicitHeight
                      Label { id: mTitle; font.pixelSize: Style.font.caption; color: Util.alpha(root.ink, 0.7); text: strings.t("audio.micGain") }
                      Label {
                        anchors.right: parent.right
                        font.pixelSize: Style.font.caption
                        font.weight: Font.DemiBold
                        color: root.liveMicMuted ? root.hotColor : root.okColor
                        text: root.liveMicMuted
                              ? strings.t("audio.micMuted")
                              : Commons.I18n.formatNumber(root.liveMicPct, 0) + " % · " + strings.t("audio.micShort")
                      }
                    }
                    DragSlider {
                      width: parent.width
                      minVal: 0; maxVal: 100; step: 2
                      value: root.liveMicPct
                      muted: root.liveMicMuted
                      onMoved: function (p) { root.setMicVolume(p) }
                    }
                  }
                }

                // AI Mic Noise Cancellation toggle (RNNoise real-time neural voice filter)
                QuickTile {
                  width: parent.width
                  icon: "\u{F036C}"
                  label: strings.t("audio.aiMic")
                  sub: root.info.ai_mic ? strings.t("audio.aiMicOn") : strings.t("audio.aiMicSub")
                  active: !!root.info.ai_mic
                  activeColor: root.okColor
                  onToggled: {
                    var v = !root.info.ai_mic
                    root.runAction(["ai-mic", v ? "1" : "0"], { ai_mic: v })
                  }
                }
              }
            }
          }

          // =================================================== TAB 3: DISPLAY
          Column {
            visible: root.view === "display"
            width: parent.width
            spacing: Style.spaceReal(11)

            // Tianma 3K Panel & Brightness Studio Card
            BentoCard {
              width: parent.width
              height: blCardCol.implicitHeight + Style.spaceReal(20)
              Column {
                id: blCardCol
                x: Style.spaceReal(12); y: Style.spaceReal(10)
                width: parent.width - Style.spaceReal(24)
                spacing: Style.spaceReal(9)

                Item {
                  width: parent.width; height: blTitle.implicitHeight
                  SectionTitle { id: blTitle; text: strings.t("sec.panel") }
                  Label {
                    anchors.right: parent.right
                    font.pixelSize: Style.font.caption
                    font.weight: Font.DemiBold
                    text: strings.t("disp.nits")
                      .arg(Commons.I18n.formatNumber(root.shownBrightnessPct, 0))
                      .arg(Commons.I18n.formatNumber(root.shownBrightnessNits, 0))
                  }
                }

                DragSlider {
                  width: parent.width
                  minVal: 4; maxVal: 100; step: 2
                  value: root.shownBrightnessPct
                  onMoved: function (p) {
                    root.liveBrightnessPct = p
                    root.liveBrightnessNits = Math.round(p / 100 * 497)
                    root.runAction(["brightness", String(p)], { brightness_pct: p, brightness_nits: root.liveBrightnessNits })
                  }
                }

                // 1-click brightness presets
                Row {
                  width: parent.width
                  spacing: Style.spaceReal(6)
                  readonly property real pw: (width - spacing * 3) / 4
                  Repeater {
                    model: [25, 50, 75, 100]
                    Rectangle {
                      required property int modelData
                      readonly property bool near: Math.abs(root.shownBrightnessPct - modelData) <= 3
                      width: parent.pw
                      height: Style.spaceReal(26)
                      radius: Math.max(6, Style.cornerRadius)
                      color: near ? Util.alpha(root.accent, 0.2) : Util.alpha(root.ink, bpM.containsMouse ? 0.09 : 0.045)
                      border.width: 1
                      border.color: near ? Util.alpha(root.accent, 0.45) : Util.alpha(root.ink, 0.06)
                      Label {
                        anchors.centerIn: parent
                        font.pixelSize: Style.font.caption
                        font.weight: parent.near ? Font.DemiBold : Font.Normal
                        text: Commons.I18n.formatNumber(modelData, 0) + " %"
                      }
                      MouseArea {
                        id: bpM
                        anchors.fill: parent
                        hoverEnabled: true
                        cursorShape: Qt.PointingHandCursor
                        onClicked: {
                          root.liveBrightnessPct = modelData
                          root.liveBrightnessNits = Math.round(modelData / 100 * 497)
                          root.runAction(["brightness", String(modelData)], { brightness_pct: modelData, brightness_nits: root.liveBrightnessNits })
                        }
                      }
                    }
                  }
                }
              }
            }

            // Refresh Rate, VRR & 10-Bit Color Mode Card
            BentoCard {
              width: parent.width
              height: dispCardCol.implicitHeight + Style.spaceReal(20)
              Column {
                id: dispCardCol
                x: Style.spaceReal(12); y: Style.spaceReal(10)
                width: parent.width - Style.spaceReal(24)
                spacing: Style.spaceReal(9)

                SectionTitle { text: strings.t("sec.display") }

                Row {
                  width: parent.width
                  spacing: Style.spaceReal(10)
                  Column {
                    width: (parent.width - Style.spaceReal(10)) * 0.42
                    spacing: Style.spaceReal(4)
                    Label { font.pixelSize: Style.font.caption; color: Util.alpha(root.ink, 0.65); text: strings.t("disp.hz") }
                    SegmentedControl {
                      width: parent.width
                      currentKey: String(root.info.display_hz)
                      items: [
                        { key: "120", label: "120 Hz" },
                        { key: "165", label: "165 Hz" }
                      ]
                      onChosen: function (k) { root.runAction(["display-hz", k], { display_hz: Number(k) }) }
                    }
                  }
                  Column {
                    width: (parent.width - Style.spaceReal(10)) * 0.58
                    spacing: Style.spaceReal(4)
                    Label { font.pixelSize: Style.font.caption; color: Util.alpha(root.ink, 0.65); text: strings.t("disp.vrr") }
                    SegmentedControl {
                      width: parent.width
                      currentKey: String(root.info.display_vrr)
                      items: [
                        { key: "0", label: strings.t("disp.vrrOff") },
                        { key: "2", label: strings.t("disp.vrrFull") },
                        { key: "1", label: strings.t("disp.vrrAlways") }
                      ]
                      onChosen: function (k) { root.runAction(["display-vrr", k], { display_vrr: Number(k) }) }
                    }
                  }
                }

                Column {
                  width: parent.width; spacing: Style.spaceReal(4)
                  Label { font.pixelSize: Style.font.caption; color: Util.alpha(root.ink, 0.65); text: strings.t("disp.color") }
                  SegmentedControl {
                    width: parent.width
                    currentKey: root.info.display_color === "edid" ? "edid" : "vivid"
                    activeTint: root.info.display_color !== "edid" ? Util.alpha(root.accent, 0.22) : Util.alpha(root.ink, 0.14)
                    items: [
                      { key: "vivid", label: strings.t("disp.dcip3") },
                      { key: "edid",  label: strings.t("disp.edid") }
                    ]
                    onChosen: function (k) { root.runAction(["display-color", k], { display_color: k }) }
                  }
                }
              }
            }

            // Color Temperature & Intel ISH Ambient Sensor Studio
            BentoCard {
              width: parent.width
              height: warmCol.implicitHeight + Style.spaceReal(20)
              Column {
                id: warmCol
                x: Style.spaceReal(12); y: Style.spaceReal(10)
                width: parent.width - Style.spaceReal(24)
                spacing: Style.spaceReal(9)

                Item {
                  width: parent.width; height: wTitle.implicitHeight
                  SectionTitle { id: wTitle; text: strings.t("sec.warmth") }
                  Label {
                    anchors.right: parent.right
                    font.pixelSize: Style.font.caption
                    color: Util.alpha(root.ink, 0.65)
                    text: {
                      var k = root.info.applied_k || (root.info.manual_temp >= 3000 ? root.info.manual_temp : 0)
                      return k ? Commons.I18n.formatNumber(k, 0) + " K" : strings.t("disp.neutral")
                    }
                  }
                }

                DragSlider {
                  width: parent.width
                  minVal: 3000; maxVal: 6500; step: 100; warmTrack: true
                  value: root.info.eye_care ? 4000
                         : (root.info.manual_temp >= 3000 ? root.info.manual_temp
                            : (root.info.applied_k ? root.info.applied_k : 6500))
                  onMoved: function (k) {
                    var mt = k >= 6450 ? 0 : k
                    root.runAction(["temp", String(k)], { manual_temp: mt, true_tone: false, eye_care: false, applied_k: mt || null })
                  }
                }

                Row {
                  width: parent.width
                  spacing: Style.spaceReal(8)
                  readonly property real pw: (width - spacing * 2) / 3
                  QuickTile {
                    width: parent.pw
                    icon: "\u{F00DE}"
                    label: strings.t("amb.auto")
                    sub: root.info.lux !== null ? Commons.I18n.formatNumber(Math.round(root.info.lux), 0) + " lx" : strings.t("amb.off")
                    active: root.info.auto_brightness
                    onToggled: {
                      var v = !root.info.auto_brightness
                      root.runAction(["ambient", "auto_brightness", v ? "1" : "0"], { auto_brightness: v })
                    }
                  }
                  QuickTile {
                    width: parent.pw
                    icon: "\u{F0599}"
                    label: strings.t("amb.trueTone")
                    sub: root.info.kelvin ? Commons.I18n.formatNumber(root.info.kelvin, 0) + " K" : strings.t("amb.off")
                    active: root.info.true_tone
                    onToggled: {
                      var v = !root.info.true_tone
                      root.runAction(["ambient", "true_tone", v ? "1" : "0"], { true_tone: v, manual_temp: v ? 0 : root.info.manual_temp })
                    }
                  }
                  QuickTile {
                    width: parent.pw
                    icon: "\u{F0594}"
                    label: strings.t("amb.eyeCare")
                    sub: "4000 K"
                    active: root.info.eye_care
                    onToggled: {
                      var v = !root.info.eye_care
                      root.runAction(["ambient", "eye_care", v ? "1" : "0"], { eye_care: v, manual_temp: v ? 0 : root.info.manual_temp })
                    }
                  }
                }
              }
            }
          }

          // ================================================== TAB 4: HARDWARE
          Column {
            visible: root.view === "hardware"
            width: parent.width
            spacing: Style.spaceReal(11)

            // Live Dual-Trace Thermal & Power Sparkline Card
            BentoCard {
              width: parent.width
              height: sparkCol.implicitHeight + Style.spaceReal(20)
              Column {
                id: sparkCol
                x: Style.spaceReal(12); y: Style.spaceReal(10)
                width: parent.width - Style.spaceReal(24)
                spacing: Style.spaceReal(7)

                Item {
                  width: parent.width; height: spTitle.implicitHeight
                  SectionTitle { id: spTitle; text: strings.t("sec.sparkline") }
                  Row {
                    anchors.right: parent.right
                    spacing: Style.spaceReal(10)
                    Row {
                      spacing: Style.spaceReal(4)
                      Rectangle { width: 7; height: 7; radius: 4; color: root.accent; anchors.verticalCenter: parent.verticalCenter }
                      Label {
                        font.pixelSize: Style.font.caption; font.weight: Font.DemiBold
                        text: root.info.cpu_temp !== null ? Commons.I18n.formatNumber(root.info.cpu_temp, 0) + " °C" : "--"
                      }
                    }
                    Row {
                      spacing: Style.spaceReal(4)
                      Rectangle { width: 7; height: 7; radius: 4; color: root.coolColor; anchors.verticalCenter: parent.verticalCenter }
                      Label {
                        font.pixelSize: Style.font.caption; font.weight: Font.DemiBold
                        readonly property var spw: (root.info.psys_w !== null && root.info.psys_w !== undefined) ? root.info.psys_w : root.info.power_w
                        text: spw !== null ? Commons.I18n.formatNumber(spw, spw < 10 ? 1 : 0) + " W" : "--"
                      }
                    }
                  }
                }

                Canvas {
                  id: sparkCanvas
                  width: parent.width
                  height: Style.spaceReal(72)
                  property var tPts: root.tempHistory
                  property var pPts: root.powerHistory
                  onTPtsChanged: requestPaint()
                  onPPtsChanged: requestPaint()
                  onWidthChanged: requestPaint()
                  onPaint: {
                    var ctx = getContext("2d")
                    ctx.reset()
                    var w = width, h = height
                    // Subtle grid lines
                    for (var g = 1; g <= 3; g++) {
                      var gy = Math.round(h * g / 4) + 0.5
                      ctx.strokeStyle = Qt.rgba(root.ink.r, root.ink.g, root.ink.b, 0.07)
                      ctx.lineWidth = 1
                      ctx.beginPath(); ctx.moveTo(0, gy); ctx.lineTo(w, gy); ctx.stroke()
                    }
                    function drawSeries(arr, minV, maxV, col, fillAlpha) {
                      if (!arr || arr.length < 1) return
                      var pts = arr.length === 1 ? [arr[0], arr[0]] : arr
                      var span = Math.max(1, maxV - minV)
                      ctx.beginPath()
                      for (var i = 0; i < pts.length; i++) {
                        var x = (i / Math.max(1, pts.length - 1)) * w
                        var y = h - 4 - (Math.max(0, Math.min(1, (pts[i] - minV) / span)) * (h - 8))
                        if (i === 0) ctx.moveTo(x, y); else ctx.lineTo(x, y)
                      }
                      ctx.strokeStyle = col
                      ctx.lineWidth = 2
                      ctx.stroke()
                      if (fillAlpha > 0) {
                        ctx.lineTo(w, h); ctx.lineTo(0, h); ctx.closePath()
                        var gr = ctx.createLinearGradient(0, 0, 0, h)
                        gr.addColorStop(0, Qt.rgba(col.r, col.g, col.b, fillAlpha))
                        gr.addColorStop(1, Qt.rgba(col.r, col.g, col.b, 0.01))
                        ctx.fillStyle = gr
                        ctx.fill()
                      }
                    }
                    drawSeries(pPts, 0, 70, root.coolColor, 0.14)
                    drawSeries(tPts, 25, 100, root.accent, 0.22)
                  }
                }
              }
            }

            // 6-Sensor Silicon & Thermal Matrix (3x2)
            Column {
              width: parent.width
              spacing: Style.spaceReal(6)
              SectionTitle { text: strings.t("sec.sensors") }
              Grid {
                width: parent.width
                columns: 3
                columnSpacing: Style.spaceReal(8)
                rowSpacing: Style.spaceReal(8)
                readonly property real cw: (width - columnSpacing * 2) / 3

                StatTile {
                  width: parent.cw
                  label: strings.t("hw.cpuPkg")
                  barColor: (root.info.cpu_temp || 0) >= 82 ? root.hotColor : (root.info.cpu_temp || 0) >= 65 ? root.warnColor : root.okColor
                  value: root.info.cpu_temp !== null ? Commons.I18n.formatNumber(root.info.cpu_temp, 0) : "--"
                  unit: "°C"
                  sub: root.info.cpu_ghz !== null ? Commons.I18n.formatNumber(root.info.cpu_ghz, 2) + " GHz" : ""
                  ratio: ((root.info.cpu_temp || 30) - 25) / 75
                }
                StatTile {
                  width: parent.cw
                  label: strings.t("hw.gpu")
                  barColor: root.coolColor
                  value: root.info.gpu_mhz !== null ? Commons.I18n.formatNumber(root.info.gpu_mhz, 0) : "--"
                  unit: "MHz"
                  sub: strings.t("hw.maxMhz").arg(Commons.I18n.formatNumber(root.info.gpu_max_mhz || 2250, 0))
                  ratio: (root.info.gpu_mhz || 0) / Math.max(1000, root.info.gpu_max_mhz || 2250)
                }
                StatTile {
                  width: parent.cw
                  label: strings.t("hw.ram")
                  barColor: (root.info.ram_pct || 0) >= 85 ? root.warnColor : root.okColor
                  value: root.info.ram_used_gb !== null ? Commons.I18n.formatNumber(root.info.ram_used_gb, 1) : "--"
                  unit: "GB"
                  sub: root.info.ram_free_gb !== null
                       ? strings.t("stat.ramSub").arg(Commons.I18n.formatNumber(root.info.ram_free_gb, 1))
                       : ""
                  sub2: root.info.ram_pct !== null ? Commons.I18n.formatNumber(root.info.ram_pct, 0) + " %" : ""
                  ratio: (root.info.ram_pct || 0) / 100
                }
                StatTile {
                  width: parent.cw
                  label: strings.t("hw.ssd1")
                  barColor: (root.info.nvme1_temp || 0) >= 65 ? root.warnColor : root.okColor
                  value: root.info.nvme1_temp !== null ? Commons.I18n.formatNumber(root.info.nvme1_temp, 0) : "--"
                  unit: "°C"
                  sub: "NVMe 0"
                  ratio: ((root.info.nvme1_temp || 30) - 20) / 60
                }
                StatTile {
                  width: parent.cw
                  label: strings.t("hw.ssd2")
                  barColor: (root.info.nvme2_temp || 0) >= 65 ? root.warnColor : root.okColor
                  value: root.info.nvme2_temp !== null ? Commons.I18n.formatNumber(root.info.nvme2_temp, 0) : "--"
                  unit: "°C"
                  sub: "NVMe 1"
                  ratio: ((root.info.nvme2_temp || 30) - 20) / 60
                }
                StatTile {
                  width: parent.cw
                  label: strings.t("hw.wifi")
                  barColor: (root.info.wifi_temp || 0) >= 75 ? root.warnColor : root.okColor
                  value: root.info.wifi_temp !== null ? Commons.I18n.formatNumber(root.info.wifi_temp, 0) : "--"
                  unit: "°C"
                  sub: "Intel CNVi"
                  ratio: ((root.info.wifi_temp || 35) - 20) / 70
                }
              }
            }

            // Battery Health & Hardware Charge Guard Card
            BentoCard {
              width: parent.width
              height: batCardCol.implicitHeight + Style.spaceReal(20)
              Column {
                id: batCardCol
                x: Style.spaceReal(12); y: Style.spaceReal(10)
                width: parent.width - Style.spaceReal(24)
                spacing: Style.spaceReal(8)

                Item {
                  width: parent.width; height: Math.max(bTitle.implicitHeight, topUpPill.height)
                  SectionTitle {
                    id: bTitle
                    anchors.verticalCenter: parent.verticalCenter
                    text: strings.t("sec.battery")
                  }
                  Rectangle {
                    id: topUpPill
                    anchors.right: parent.right
                    anchors.verticalCenter: parent.verticalCenter
                    height: Style.spaceReal(24)
                    width: topUpTxt.implicitWidth + Style.spaceReal(16)
                    radius: height / 2
                    color: root.info.top_up_once ? Util.alpha(root.okColor, 0.22) : Util.alpha(root.ink, topUpM.containsMouse ? 0.12 : 0.06)
                    border.width: 1
                    border.color: root.info.top_up_once ? Util.alpha(root.okColor, 0.55) : Util.alpha(root.ink, 0.08)
                    Label {
                      id: topUpTxt
                      anchors.centerIn: parent
                      font.pixelSize: Math.max(10, Style.font.caption - 0.5)
                      font.weight: root.info.top_up_once ? Font.DemiBold : Font.Normal
                      color: root.info.top_up_once ? root.okColor : Util.alpha(root.ink, 0.8)
                      text: strings.t(root.info.top_up_once ? "bat.topUpActive" : "bat.topUp")
                    }
                    MouseArea {
                      id: topUpM
                      anchors.fill: parent
                      hoverEnabled: true
                      cursorShape: Qt.PointingHandCursor
                      onClicked: {
                        var next = !root.info.top_up_once
                        root.runAction(["top-up-once"], { top_up_once: next, charge_limit: next ? 100 : root.info.charge_limit })
                      }
                    }
                  }
                }

                // Battery health telemetry bar
                Column {
                  width: parent.width
                  spacing: Style.spaceReal(4)
                  Item {
                    width: parent.width; height: bhLbl.implicitHeight
                    Label {
                      id: bhLbl
                      font.pixelSize: Style.font.caption
                      font.weight: Font.DemiBold
                      color: root.okColor
                      text: root.info.bat_health_pct !== null
                            ? strings.t("bat.health").arg(Commons.I18n.formatNumber(root.info.bat_health_pct, 1))
                            : ""
                    }
                    Label {
                      anchors.right: parent.right
                      font.pixelSize: Math.max(10, Style.font.caption - 0.5)
                      color: Util.alpha(root.ink, 0.55)
                      text: (root.info.bat_full_wh !== null && root.info.bat_design_wh !== null)
                            ? strings.t("bat.spec")
                                .arg(Commons.I18n.formatNumber(root.info.bat_full_wh, 1))
                                .arg(Commons.I18n.formatNumber(root.info.bat_design_wh, 1))
                                .arg(root.info.bat_model || "BAT0")
                                .arg(Commons.I18n.formatNumber(root.info.bat_volts || 0, 1))
                            : ""
                    }
                  }
                  Rectangle {
                    width: parent.width; height: Style.spaceReal(5); radius: height / 2
                    color: Util.alpha(root.ink, 0.09)
                    Rectangle {
                      height: parent.height; radius: parent.radius
                      width: parent.width * Math.max(0.05, Math.min(1, (root.info.bat_health_pct || 95) / 100))
                      color: root.okColor
                    }
                  }
                }

                SegmentedControl {
                  width: parent.width
                  currentKey: String(root.info.charge_limit)
                  activeTint: root.info.charge_limit < 100 ? Util.alpha(root.okColor, 0.22) : Util.alpha(root.ink, 0.14)
                  items: [
                    { key: "60",  label: "60 %" },
                    { key: "70",  label: "70 %" },
                    { key: "80",  label: "80 %" },
                    { key: "90",  label: "90 %" },
                    { key: "100", label: strings.t("bat.off") }
                  ]
                  onChosen: function (k) { root.runAction(["charge-limit", k], { charge_limit: Number(k), top_up_once: false }) }
                }

                // Smart AC / Battery auto-switch (165 Hz AC <-> 120 Hz + Balanced on battery)
                QuickTile {
                  width: parent.width
                  icon: "\u{F0084}"
                  label: strings.t("amb.autoAc")
                  sub: strings.t("amb.autoAcSub")
                  active: !!root.info.auto_ac_profile
                  activeColor: root.okColor
                  onToggled: {
                    var v = !root.info.auto_ac_profile
                    root.runAction(["auto-ac", v ? "1" : "0"], { auto_ac_profile: v })
                  }
                }
              }
            }

            // Live Hardware Subsystem Verification Strip
            Flow {
              width: parent.width
              spacing: Style.spaceReal(6)
              Repeater {
                model: [
                  { ok: root.info.has_driver,  label: strings.t("pill.driver") },
                  { ok: root.info.has_mic_led, label: strings.t("pill.micLed") },
                  { ok: root.info.bit10,       label: strings.t("pill.bit10") },
                  { ok: root.info.display_vrr > 0, label: strings.t("pill.vrr") },
                  { ok: root.info.has_ambient, label: strings.t("pill.ish") },
                  { ok: root.info.has_driver,  label: strings.t("pill.sleep") }
                ]
                Rectangle {
                  required property var modelData
                  height: Style.spaceReal(24)
                  width: dgRow.implicitWidth + Style.spaceReal(14)
                  radius: height / 2
                  color: Util.alpha(modelData.ok ? root.okColor : root.ink, modelData.ok ? 0.1 : 0.05)
                  border.width: 1
                  border.color: Util.alpha(modelData.ok ? root.okColor : root.ink, modelData.ok ? 0.3 : 0.08)
                  Row {
                    id: dgRow
                    anchors.centerIn: parent
                    spacing: Style.spaceReal(5)
                    Rectangle {
                      width: Style.spaceReal(5); height: width; radius: width / 2
                      anchors.verticalCenter: parent.verticalCenter
                      color: modelData.ok ? root.okColor : Util.alpha(root.ink, 0.3)
                    }
                    Label {
                      text: modelData.label
                      font.pixelSize: Math.max(10, Style.font.caption - 1)
                      color: Util.alpha(root.ink, modelData.ok ? 0.78 : 0.45)
                    }
                  }
                }
              }
            }
          }
        }
      }
    }
  }
}
