import QtQuick
import Quickshell
import Quickshell.Io
import qs.Commons
import qs.Commons as Commons
import qs.Ui

// Redmi Control Center: native hardware, Dolby Atmos speaker tuning, 10-bit
// Display P3/VRR, ambient True Tone/Auto-Brightness, overdrive, and charge
// limit for the REDMI Book Pro 16 2025 (TM2409).
Panel {
  id: root
  moduleName: "tad.redmi"
  ipcTarget: "tadredmi"
  implicitWidth: button.implicitWidth
  implicitHeight: button.implicitHeight
  readonly property bool vertical: root.bar ? root.bar.vertical === true : false
  readonly property real openPanelIndicatorWidth: root.vertical ? 0 : button.labelWidth

  Translations { id: strings; directory: Qt.resolvedUrl("i18n") }

  readonly property color surface: Commons.Color.popups.background
  readonly property color ink: Commons.Color.popups.text
  readonly property color accent: Commons.Color.accent
  readonly property color okColor: "#4cc36b"

  property var info: ({
    perf: "smart",
    perf_ui: "smart",
    high_ac: false,
    ac: false,
    cpu_temp: null,
    pl1_w: 28,
    stay_awake: false,
    has_mic_led: true,
    charge_limit: 70,
    audio_mode: "dynamic",
    on_speakers: true,
    display_hz: 165,
    bit10: true,
    display_color: "edid",
    display_vrr: 2,
    auto_brightness: false,
    true_tone: false,
    eye_care: false,
    lux: null,
    kelvin: null,
    applied_k: null,
    has_ambient: true
  })

  // Exact Dolby 20-band speaker calibration curves (dB) from 1D72:2409 XML
  readonly property var curves: ({
    dynamic: [5, 8, 8, 6, 1, -1, 0, 0, 3, 3, 2, 0, 0, 3, 3, 4, 6, 9, 8, 6],
    music:   [5, 8, 8, 6, 1, -1, 0, 0, 3, 3, 2, 0, 0, 3, 3, 4, 6, 9, 8, 6],
    movie:   [5.5, 9, 8.5, 6, 1, -1, 0, 0.5, 4, 4, 3, 0.5, 0, 3.5, 3.5, 4.5, 6, 9, 8, 6],
    voice:   [0, 0, 0, 0, 6, 1, 0, 0, 3, 3, 2, 0, 0, 3, 3, 4, 0, 0, 0, 0],
    off:     [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
  })

  readonly property string ctrlBin: Quickshell.env("HOME") + "/.local/bin/redmi-ctrl"

  Process {
    id: statusProc
    command: [root.ctrlBin, "status"]
    stdout: StdioCollector {
      onStreamFinished: {
        try {
          var o = JSON.parse(String(text || ""))
          if (o && typeof o === "object") root.info = o
        } catch (e) {}
      }
    }
  }

  property var actionQueue: []
  Process {
    id: actionProc
    onExited: {
      if (root.actionQueue.length > 0) {
        var q = root.actionQueue.slice()
        var next = q.shift()
        root.actionQueue = q
        actionProc.command = [root.ctrlBin].concat(next)
        actionProc.running = true
      } else {
        refreshAfterAction.restart()
      }
    }
  }
  Timer { id: refreshAfterAction; interval: 80; onTriggered: root.refresh() }

  function refresh() {
    if (!statusProc.running) statusProc.running = true
  }

  function runAction(args, patch) {
    if (patch) {
      var next = {}
      for (var k in root.info) next[k] = root.info[k]
      for (var p in patch) next[p] = patch[p]
      root.info = next
    }
    if (actionProc.running) {
      var q = root.actionQueue.slice()
      q.push(args)
      root.actionQueue = q
    } else {
      actionProc.command = [root.ctrlBin].concat(args)
      actionProc.running = true
    }
  }

  Component.onCompleted: root.refresh()
  onOpenedChanged: if (root.opened) root.refresh()

  Timer {
    interval: 2500
    running: root.opened
    repeat: true
    onTriggered: root.refresh()
  }

  function perfLabel(p) {
    if (p === "smart-quiet") return strings.t("perf.smartQuiet")
    if (p === "smart-balanced") return strings.t("perf.smartBalanced")
    if (p === "quiet" || p === "balanced" || p === "smart" || p === "turbo" || p === "extreme")
      return strings.t("perf." + p)
    return strings.t("perf.balanced")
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

  // ----------------------------------------------------------------- parts
  component Label: Text {
    textFormat: Text.PlainText
    color: Commons.Color.popups.text
    font.family: Style.font.family
    font.pixelSize: Style.font.body
  }

  component SectionTitle: Text {
    textFormat: Text.PlainText
    color: Util.alpha(Commons.Color.popups.text, 0.55)
    font.family: Style.font.family
    font.pixelSize: Style.font.caption
    font.weight: Font.DemiBold
    font.letterSpacing: 0.4
  }

  component SegmentedControl: Rectangle {
    id: seg
    property var items: []          // [{ key, label, disabled }]
    property var currentKey: ""
    property color activeTint: Util.alpha(Commons.Color.popups.text, 0.14)
    signal chosen(var key)

    height: Style.spaceReal(30)
    radius: Math.max(7, Style.cornerRadius + 1)
    color: Util.alpha(Commons.Color.popups.text, 0.05)

    readonly property real cellW: items.length > 0 ? (width - Style.spaceReal(6)) / items.length : 0
    readonly property int selectedIdx: {
      for (var i = 0; i < items.length; i++) if (items[i].key === currentKey) return i
      return -1
    }

    Rectangle {
      visible: seg.selectedIdx >= 0
      x: Style.spaceReal(3) + Math.max(0, seg.selectedIdx) * seg.cellW
      y: Style.spaceReal(3)
      width: seg.cellW
      height: seg.height - Style.spaceReal(6)
      radius: Math.max(5, Style.cornerRadius - 1)
      color: seg.activeTint
      Behavior on x { NumberAnimation { duration: Style.duration(170); easing.type: Easing.Bezier; easing.bezierCurve: Style.easeOut } }
    }

    Row {
      x: Style.spaceReal(3)
      y: Style.spaceReal(3)
      Repeater {
        model: seg.items
        delegate: MouseArea {
          required property var modelData
          required property int index
          readonly property bool isSel: index === seg.selectedIdx
          readonly property bool isDis: !!modelData.disabled
          width: seg.cellW
          height: seg.height - Style.spaceReal(6)
          hoverEnabled: !isDis
          cursorShape: isDis ? Qt.ArrowCursor : Qt.PointingHandCursor
          onClicked: if (!isDis) seg.chosen(modelData.key)
          Rectangle {
            anchors.fill: parent
            radius: Math.max(5, Style.cornerRadius - 1)
            color: Util.alpha(Commons.Color.popups.text, 0.05)
            visible: parent.containsMouse && !parent.isSel && !parent.isDis
          }
          Text {
            anchors.centerIn: parent
            textFormat: Text.PlainText
            text: modelData.label
            color: parent.isDis
                   ? Util.alpha(Commons.Color.popups.text, 0.25)
                   : (parent.isSel ? Commons.Color.popups.text : Util.alpha(Commons.Color.popups.text, 0.62))
            font.family: Style.font.family
            font.pixelSize: Style.font.caption
            font.weight: parent.isSel ? Font.DemiBold : Font.Normal
          }
        }
      }
    }
  }

  component FeaturePill: Rectangle {
    id: pill
    property string icon: ""
    property string label: ""
    property bool active: false
    signal toggled()

    height: Style.spaceReal(34)
    radius: Math.max(7, Style.cornerRadius + 1)
    color: active ? Util.alpha(Commons.Color.accent, 0.18)
                  : (pillMouse.containsMouse ? Util.alpha(Commons.Color.popups.text, 0.08) : Util.alpha(Commons.Color.popups.text, 0.045))
    border.width: 1
    border.color: active ? Util.alpha(Commons.Color.accent, 0.55) : Util.alpha(Commons.Color.popups.text, 0.07)

    Behavior on color { ColorAnimation { duration: Style.duration(140) } }
    Behavior on border.color { ColorAnimation { duration: Style.duration(140) } }

    Row {
      anchors.centerIn: parent
      spacing: Style.spaceReal(6)
      Text {
        textFormat: Text.PlainText
        text: pill.icon
        color: pill.active ? Commons.Color.accent : Util.alpha(Commons.Color.popups.text, 0.6)
        font.family: Style.font.family
        font.pixelSize: Style.font.body
        anchors.verticalCenter: parent.verticalCenter
      }
      Text {
        textFormat: Text.PlainText
        text: pill.label
        color: pill.active ? Commons.Color.popups.text : Util.alpha(Commons.Color.popups.text, 0.72)
        font.family: Style.font.family
        font.pixelSize: Style.font.caption
        font.weight: pill.active ? Font.DemiBold : Font.Normal
        anchors.verticalCenter: parent.verticalCenter
      }
    }

    MouseArea {
      id: pillMouse
      anchors.fill: parent
      hoverEnabled: true
      cursorShape: Qt.PointingHandCursor
      onClicked: pill.toggled()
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
    contentWidth: popup.fittedContentWidth(Style.space(440))
    contentHeight: popup.fittedContentHeight(panel.implicitHeight)

    PanelKeyCatcher {
      id: keyCatcher
      anchors.fill: parent
      onMoveRequested: function (dx, dy) { if (dy !== 0) root.scrollBy(dy) }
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
          spacing: Style.spaceReal(14)

          // ---- Header ----
          Item {
            width: parent.width
            height: Math.max(headLeft.implicitHeight, headRight.implicitHeight)
            Row {
              id: headLeft
              spacing: Style.spaceReal(8)
              anchors.verticalCenter: parent.verticalCenter
              Label {
                text: "\u{F0322}"
                font.pixelSize: Style.font.heading
                color: root.accent
                anchors.verticalCenter: parent.verticalCenter
              }
              Label {
                text: strings.t("title")
                font.pixelSize: Style.font.title
                font.weight: Font.DemiBold
                anchors.verticalCenter: parent.verticalCenter
              }
            }
            Rectangle {
              id: headRight
              anchors.right: parent.right
              anchors.verticalCenter: parent.verticalCenter
              height: headChip.implicitHeight + Style.spaceReal(8)
              width: headChip.implicitWidth + Style.spaceReal(14)
              radius: height / 2
              color: Util.alpha(root.ink, 0.06)
              Label {
                id: headChip
                anchors.centerIn: parent
                font.pixelSize: Style.font.caption
                color: Util.alpha(root.ink, 0.78)
                text: {
                  var parts = []
                  if (root.info.cpu_temp !== null && root.info.cpu_temp !== undefined)
                    parts.push(Commons.I18n.formatNumber(root.info.cpu_temp, 0) + " °C")
                  parts.push(Commons.I18n.formatNumber(root.info.display_hz || 165, 0) + " Hz")
                  if (root.info.bit10) parts.push("10-bit")
                  return parts.join(" · ")
                }
              }
            }
          }

          // ---- 1. Performance Mode (Xiaomi CMD 0x08) ----
          Column {
            width: parent.width
            spacing: Style.spaceReal(6)
            Item {
              width: parent.width
              height: perfTitle.implicitHeight
              SectionTitle { id: perfTitle; text: strings.t("sec.perf") }
              Label {
                anchors.right: parent.right
                font.pixelSize: Style.font.caption
                color: Util.alpha(root.ink, 0.62)
                text: {
                  var s = root.perfLabel(root.info.perf)
                  if (root.info.pl1_w) s += " · " + strings.t("perf.pl1").arg(Commons.I18n.formatNumber(root.info.pl1_w, 0))
                  return s
                }
              }
            }
            SegmentedControl {
              width: parent.width
              currentKey: root.info.perf_ui
              activeTint: (root.info.perf_ui === "turbo" || root.info.perf_ui === "extreme")
                          ? Util.alpha(root.accent, 0.25)
                          : Util.alpha(root.ink, 0.14)
              items: [
                { key: "balanced", label: strings.t("perf.balanced") },
                { key: "turbo", label: strings.t("perf.turbo") },
                { key: "extreme", label: strings.t("perf.extreme") }
              ]
              onChosen: function (k) {
                root.runAction(["perf", k], { perf: k, perf_ui: k })
              }
            }
          }

          // ---- 2. Dolby Atmos Speaker Audio (1D72:2409) ----
          Column {
            width: parent.width
            spacing: Style.spaceReal(6)
            Item {
              width: parent.width
              height: audioTitle.implicitHeight
              SectionTitle { id: audioTitle; text: strings.t("sec.audio") }
              Label {
                anchors.right: parent.right
                font.pixelSize: Style.font.caption
                color: root.info.on_speakers ? Util.alpha(root.ink, 0.62) : root.accent
                text: root.info.on_speakers ? strings.t("audio.speakers") : strings.t("audio.external")
              }
            }
            SegmentedControl {
              width: parent.width
              currentKey: root.info.audio_mode
              activeTint: root.info.audio_mode !== "off" ? Util.alpha(root.accent, 0.22) : Util.alpha(root.ink, 0.14)
              items: [
                { key: "dynamic", label: strings.t("audio.dynamic") },
                { key: "music", label: strings.t("audio.music") },
                { key: "movie", label: strings.t("audio.movie") },
                { key: "voice", label: strings.t("audio.voice") },
                { key: "off", label: strings.t("audio.off") }
              ]
              onChosen: function (k) {
                root.runAction(["audio", k], { audio_mode: k })
              }
            }
            // Live 20-band Dolby frequency response preview card
            Rectangle {
              width: parent.width
              height: Style.spaceReal(64)
              radius: Math.max(7, Style.cornerRadius + 1)
              color: Util.alpha(root.ink, 0.04)

              Canvas {
                id: eqCanvas
                x: Style.spaceReal(10)
                y: Style.spaceReal(8)
                width: parent.width - Style.spaceReal(20)
                height: parent.height - Style.spaceReal(26)
                property var pts: root.curves[root.info.audio_mode] || root.curves.off
                property bool active: root.info.audio_mode !== "off"
                onPtsChanged: requestPaint()
                onActiveChanged: requestPaint()
                onWidthChanged: requestPaint()
                onPaint: {
                  var ctx = getContext("2d")
                  ctx.reset()
                  var w = width, h = height, p = pts
                  if (!p || p.length < 2) return
                  // 0 dB baseline (range -2..+10 dB)
                  function yOf(db) { return h - ((db + 2) / 12) * h }
                  var y0 = Math.round(yOf(0)) + 0.5
                  ctx.strokeStyle = Qt.rgba(root.ink.r, root.ink.g, root.ink.b, 0.12)
                  ctx.lineWidth = 1
                  ctx.beginPath(); ctx.moveTo(0, y0); ctx.lineTo(w, y0); ctx.stroke()

                  // Curve path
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
                  var strokeCol = active ? root.accent : Qt.rgba(root.ink.r, root.ink.g, root.ink.b, 0.35)
                  ctx.strokeStyle = strokeCol
                  ctx.lineWidth = 1.8
                  ctx.stroke()

                  if (active) {
                    ctx.lineTo(w, y0)
                    ctx.lineTo(0, y0)
                    ctx.closePath()
                    var grad = ctx.createLinearGradient(0, 0, 0, h)
                    grad.addColorStop(0, Qt.rgba(root.accent.r, root.accent.g, root.accent.b, 0.28))
                    grad.addColorStop(1, Qt.rgba(root.accent.r, root.accent.g, root.accent.b, 0.02))
                    ctx.fillStyle = grad
                    ctx.fill()
                  }
                }
              }

              Item {
                x: Style.spaceReal(10)
                anchors.bottom: parent.bottom
                anchors.bottomMargin: Style.spaceReal(4)
                width: parent.width - Style.spaceReal(20)
                height: eqCap.implicitHeight
                Label {
                  id: eqCap
                  font.pixelSize: Style.font.caption
                  color: Util.alpha(root.ink, 0.48)
                  text: root.info.audio_mode === "off" ? strings.t("audio.curveOff") : strings.t("audio.curveDesc")
                }
                Row {
                  anchors.right: parent.right
                  spacing: Style.spaceReal(10)
                  visible: root.info.audio_mode !== "off"
                  Label { font.pixelSize: Style.font.caption; color: Util.alpha(root.ink, 0.38); text: strings.t("audio.bass") }
                  Label { font.pixelSize: Style.font.caption; color: Util.alpha(root.ink, 0.38); text: strings.t("audio.mids") }
                  Label { font.pixelSize: Style.font.caption; color: Util.alpha(root.ink, 0.38); text: strings.t("audio.air") }
                }
              }
            }
          }

          // ---- 3. Display & Ambient ----
          Column {
            width: parent.width
            spacing: Style.spaceReal(8)
            Item {
              width: parent.width
              height: dispTitle.implicitHeight
              SectionTitle { id: dispTitle; text: strings.t("sec.display") }
              Label {
                anchors.right: parent.right
                visible: root.info.lux !== null && root.info.lux !== undefined
                font.pixelSize: Style.font.caption
                color: Util.alpha(root.ink, 0.62)
                text: {
                  var lx = Commons.I18n.formatNumber(Math.round(root.info.lux || 0), 0)
                  var base = root.info.kelvin
                    ? strings.t("amb.room").arg(lx).arg(Commons.I18n.formatNumber(root.info.kelvin, 0))
                    : strings.t("amb.roomLux").arg(lx)
                  if (root.info.applied_k)
                    base += " → " + Commons.I18n.formatNumber(root.info.applied_k, 0) + " K"
                  return base
                }
              }
            }

            // Refresh rate + VRR side by side
            Row {
              width: parent.width
              spacing: Style.spaceReal(8)
              Column {
                width: (parent.width - Style.spaceReal(8)) * 0.42
                spacing: Style.spaceReal(4)
                Label { text: strings.t("disp.refresh"); font.pixelSize: Style.font.caption; color: Util.alpha(root.ink, 0.5) }
                SegmentedControl {
                  width: parent.width
                  currentKey: root.info.display_hz <= 130 ? 120 : 165
                  items: [
                    { key: 120, label: "120 Hz" },
                    { key: 165, label: "165 Hz" }
                  ]
                  onChosen: function (hz) {
                    root.runAction(["display-hz", String(hz)], { display_hz: hz })
                  }
                }
              }
              Column {
                width: (parent.width - Style.spaceReal(8)) * 0.58
                spacing: Style.spaceReal(4)
                Label { text: strings.t("disp.vrr"); font.pixelSize: Style.font.caption; color: Util.alpha(root.ink, 0.5) }
                SegmentedControl {
                  width: parent.width
                  currentKey: root.info.display_vrr
                  items: [
                    { key: 0, label: strings.t("disp.vrr.0") },
                    { key: 2, label: strings.t("disp.vrr.2") },
                    { key: 1, label: strings.t("disp.vrr.1") }
                  ]
                  onChosen: function (v) {
                    root.runAction(["display-vrr", String(v)], { display_vrr: v })
                  }
                }
              }
            }

            // 10-bit Color Mode
            Column {
              width: parent.width
              spacing: Style.spaceReal(4)
              Label { text: strings.t("disp.color"); font.pixelSize: Style.font.caption; color: Util.alpha(root.ink, 0.5) }
              SegmentedControl {
                width: parent.width
                currentKey: root.info.display_color
                items: [
                  { key: "edid", label: strings.t("disp.color.edid") },
                  { key: "dcip3", label: strings.t("disp.color.dcip3") },
                  { key: "hdr", label: strings.t("disp.color.hdr") }
                ]
                onChosen: function (c) {
                  root.runAction(["display-color", c], { display_color: c })
                }
              }
            }

            // 2x2 Smart toggles: Auto-Brightness, True Tone, Eye Care, Overdrive
            Grid {
              width: parent.width
              columns: 2
              columnSpacing: Style.spaceReal(8)
              rowSpacing: Style.spaceReal(8)
              readonly property real cellW: (width - columnSpacing) / 2

              FeaturePill {
                width: parent.cellW
                icon: "\u{F00DE}"
                label: strings.t("amb.auto")
                active: root.info.auto_brightness
                onToggled: {
                  var v = !root.info.auto_brightness
                  root.runAction(["ambient", "auto_brightness", v ? "1" : "0"], { auto_brightness: v })
                }
              }
              FeaturePill {
                width: parent.cellW
                icon: "\u{F0599}"
                label: strings.t("amb.trueTone")
                active: root.info.true_tone
                onToggled: {
                  var v = !root.info.true_tone
                  root.runAction(["ambient", "true_tone", v ? "1" : "0"], { true_tone: v })
                }
              }
              FeaturePill {
                width: parent.cellW
                icon: "\u{F0594}"
                label: strings.t("amb.eyeCare")
                active: root.info.eye_care
                onToggled: {
                  var v = !root.info.eye_care
                  root.runAction(["ambient", "eye_care", v ? "1" : "0"], { eye_care: v })
                }
              }
              FeaturePill {
                width: parent.cellW
                icon: "\u{F0176}"
                label: strings.t("amb.stayAwake")
                active: root.info.stay_awake
                onToggled: {
                  var v = !root.info.stay_awake
                  root.runAction(["stay-awake", v ? "1" : "0"], { stay_awake: v })
                }
              }
            }
          }

          // ---- 4. Battery & Hardware ----
          Column {
            width: parent.width
            spacing: Style.spaceReal(6)
            Item {
              width: parent.width
              height: batTitle.implicitHeight
              SectionTitle { id: batTitle; text: strings.t("sec.battery") }
              Label {
                anchors.right: parent.right
                font.pixelSize: Style.font.caption
                color: Util.alpha(root.ink, 0.62)
                text: strings.t("bat.limit") + ": " + Commons.I18n.formatNumber(root.info.charge_limit || 100, 0) + " %"
              }
            }
            SegmentedControl {
              width: parent.width
              currentKey: root.info.charge_limit >= 100 ? 100 : Math.round((root.info.charge_limit || 70) / 10) * 10
              items: [
                { key: 60, label: "60 %" },
                { key: 70, label: "70 %" },
                { key: 80, label: "80 %" },
                { key: 90, label: "90 %" },
                { key: 100, label: strings.t("bat.off") }
              ]
              onChosen: function (pct) {
                root.runAction(["charge-limit", String(pct)], { charge_limit: pct })
              }
            }

            // Subtle hardware health badges
            Row {
              topPadding: Style.spaceReal(4)
              spacing: Style.spaceReal(12)
              Repeater {
                model: [
                  { ok: root.info.has_mic_led, text: strings.t("hw.micLed") },
                  { ok: root.info.bit10, text: strings.t("hw.bit10") },
                  { ok: true, text: strings.t("hw.sleepFix") }
                ]
                delegate: Row {
                  required property var modelData
                  spacing: Style.spaceReal(5)
                  Rectangle {
                    width: Style.spaceReal(6)
                    height: width
                    radius: width / 2
                    anchors.verticalCenter: parent.verticalCenter
                    color: modelData.ok ? root.okColor : Util.alpha(root.ink, 0.3)
                  }
                  Label {
                    font.pixelSize: Style.font.caption
                    color: Util.alpha(root.ink, 0.55)
                    text: modelData.text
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
