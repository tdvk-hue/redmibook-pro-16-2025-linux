import QtQuick
import qs.Commons
import qs.Commons as Commons
import qs.Ui

// Everything inside the panel. State and actions live in BarWidget ("hub").
Column {
  id: page
  required property var hub
  required property var strings
  readonly property var info: hub.info
  readonly property color ink: Commons.Color.popups.text
  readonly property string view: hub.view
  readonly property var watts: has(info.psys_w) ? info.psys_w : info.power_w
  spacing: Style.spaceReal(20)

  function t(key) { return strings.t(key) }
  function num(v, digits) {
    return v === null || v === undefined ? "–" : Commons.I18n.formatNumber(v, digits || 0)
  }

  function pct(v) { return t("percent").arg(num(v)) }
  function has(v) { return v !== null && v !== undefined }

  // Keyboard: controls mark themselves with "stop". The cursor goes to the
  // nearest one in the direction of the arrow; Enter or Space uses it.
  // What a reset replaced, as long as it can be undone.
  property var before: null
  readonly property int slot: info.audio_slot || 1
  onSlotChanged: before = null
  readonly property bool slotReady: Array.isArray(info.audio_eq)
  function undoReset() {
    var b = before
    before = null
    hub.runAction(["audio-eq"].concat(b.eq.map(String)), { audio_eq: b.eq })
    hub.setSoundSwitch("surround", !!b.surround)
    hub.setSoundSwitch("dialogue", !!b.dialogue)
    hub.setSoundSwitch("leveler", !!b.leveler)
  }

  property Item cursor: null
  property bool grabbed: false // an equaliser band that up and down now move
  onViewChanged: { cursor = null; grabbed = false }

  function stops() {
    var found = []
    var walk = function (item) {
      if (!item.visible || !item.enabled) return
      if (item.stop === true) found.push(item)
      for (var i = 0; i < item.children.length; i++) walk(item.children[i])
    }
    walk(page)
    return found
  }
  function move(dx, dy) {
    var all = stops()
    if (all.length === 0) return
    if (!cursor || all.indexOf(cursor) < 0) { cursor = all.find(function (s) { return s.chosenStop === true }) || all[0]; grabbed = false; return }
    if (grabbed && dy !== 0) { cursor.nudge(-dy); return }
    if (dx !== 0 && cursor.slides === true) { cursor.nudge(dx); return }
    grabbed = false
    var here = cursor.mapToItem(page, cursor.width / 2, cursor.height / 2)
    var best = null, bestCost = Infinity
    for (var i = 0; i < all.length; i++) {
      if (all[i] === cursor) continue
      var at = all[i].mapToItem(page, all[i].width / 2, all[i].height / 2)
      var along = dx !== 0 ? (at.x - here.x) * dx : (at.y - here.y) * dy
      var across = Math.abs(dx !== 0 ? at.y - here.y : at.x - here.x)
      if (along < 4 || (dx !== 0 && across > 12)) continue
      var cost = dx !== 0 ? along : along * 20 + across
      if (cost < bestCost) { bestCost = cost; best = all[i] }
    }
    if (best) cursor = best
  }
  function press() {
    if (!cursor || !cursor.visible || !cursor.enabled) { move(0, 1); return }
    if (cursor.grabs === true) grabbed = !grabbed
    else if (cursor.press) cursor.press()
  }

  component Ring: Rectangle {
    property Item around: parent
    property bool shown: false
    visible: shown
    anchors.fill: around
    anchors.margins: -Style.spaceReal(4)
    radius: Style.spaceReal(8)
    color: "transparent"
    border.width: Math.max(1, Style.spaceReal(1.5))
    border.color: Util.alpha(Commons.Color.popups.text, 0.8)
  }

  // The usual choices, plus the one in use if it is another.
  function withCurrent(numbers, now, label) {
    var all = !has(now) || numbers.indexOf(now) >= 0 ? numbers : numbers.concat([now]).sort(function (a, b) { return a - b })
    return all.map(function (n) { return { key: String(n), label: label(n) } })
  }
  function timeLeft(min) {
    if (!min) return ""
    var h = Math.floor(min / 60), m = min % 60
    return " · " + (h === 0 ? t("left.m").arg(m) : m === 0 ? t("left.h").arg(h) : t("left.hm").arg(h).arg(m))
  }
  // With one device there is nothing to choose, so its name stands by the heading.
  function only(devices) { return devices.length === 1 ? hub.sinkLabel(devices[0]) : "" }
  function degrees(v) { return v === null || v === undefined ? "–" : num(v) + " °C" }

  // -------------------------------------------------------------- parts
  component Txt: Text {
    property real strength: 1
    textFormat: Text.PlainText
    color: Util.alpha(Commons.Color.popups.text, strength)
    font.family: Style.font.family
    font.pixelSize: Style.font.body
  }
  component Note: Txt {
    strength: 0.74
    font.pixelSize: Style.font.bodySmall
    wrapMode: Text.WordWrap
  }

  // A heading with its current value at the far end.
  component Head: Item {
    property alias text: headText.text
    property alias value: headValue.text
    width: parent ? parent.width : 0
    height: headText.implicitHeight
    Txt { id: headText; font.weight: Font.DemiBold }
    Txt { id: headValue; anchors.right: parent.right; strength: 0.74 }
  }

  // Name, short explanation and a switch. The whole row is the button.
  component SwitchRow: Item {
    id: sw
    property alias label: swLabel.text
    property string note: ""
    property bool on: false
    property bool stop: true
    property bool marked: false
    signal flipped(bool to)
    function press() { flipped(!on) }
    width: parent ? parent.width : 0
    height: Math.max(swCol.implicitHeight, swTrack.height) + Style.spaceReal(4)
    opacity: enabled ? 1 : 0.4
    Ring { shown: sw.marked }
    Column {
      id: swCol
      anchors.verticalCenter: parent.verticalCenter
      width: parent.width - swTrack.width - Style.spaceReal(16)
      spacing: Style.spaceReal(2)
      Txt { id: swLabel; width: parent.width; elide: Text.ElideRight }
      Note { visible: sw.note !== ""; text: sw.note; width: parent.width }
    }
    Rectangle {
      id: swTrack
      anchors.right: parent.right
      anchors.verticalCenter: parent.verticalCenter
      width: Style.spaceReal(40); height: Style.spaceReal(24); radius: height / 2
      color: Util.alpha(Commons.Color.popups.text, sw.on ? 0.92 : swArea.containsMouse ? 0.2 : 0.14)
      Behavior on color { ColorAnimation { duration: Style.duration(140) } }
      Rectangle {
        width: Style.spaceReal(18); height: width; radius: width / 2
        anchors.verticalCenter: parent.verticalCenter
        x: sw.on ? parent.width - width - Style.spaceReal(3) : Style.spaceReal(3)
        color: sw.on ? Commons.Color.popups.background : Util.alpha(Commons.Color.popups.text, 0.75)
        Behavior on x { NumberAnimation { duration: Style.duration(140); easing.type: Easing.OutCubic } }
      }
    }
    MouseArea {
      id: swArea
      anchors.fill: parent
      hoverEnabled: true
      cursorShape: Qt.PointingHandCursor
      onClicked: sw.flipped(!sw.on)
    }
  }

  // One choice out of a few short words.
  component Choice: Rectangle {
    id: ch
    property var items: []
    property string current: ""
    property Item cursor: null
    signal chosen(string key)
    width: parent ? parent.width : 0
    height: Style.spaceReal(32)
    radius: Math.min(height / 2, Style.cornerRadius)
    color: Util.alpha(Commons.Color.popups.text, 0.06)
    Row {
      anchors.fill: parent
      anchors.margins: Style.spaceReal(3)
      Repeater {
        model: ch.items.length
        Rectangle {
          id: opt
          required property int index
          readonly property var item: ch.items[index] || ({ key: "", label: "" })
          readonly property bool on: item.key === ch.current
          readonly property bool chosenStop: on
          property bool stop: true
          function press() { ch.chosen(item.key) }
          Ring { shown: ch.cursor === opt; anchors.margins: -Style.spaceReal(2); radius: opt.radius + Style.spaceReal(2) }
          width: parent.width / Math.max(1, ch.items.length)
          height: parent.height
          radius: Math.max(0, ch.radius - Style.spaceReal(3))
          color: Util.alpha(Commons.Color.popups.text, on ? 0.16 : optArea.containsMouse ? 0.06 : 0)
          Behavior on color { ColorAnimation { duration: Style.duration(120) } }
          Txt {
            anchors.centerIn: parent
            width: Math.min(implicitWidth, parent.width - Style.spaceReal(12))
            elide: Text.ElideRight
            text: opt.item.label
            strength: opt.on ? 1 : 0.74
            font.weight: opt.on ? Font.DemiBold : Font.Normal
          }
          MouseArea {
            id: optArea
            anchors.fill: parent
            hoverEnabled: true
            cursorShape: Qt.PointingHandCursor
            onClicked: opt.press()
          }
        }
      }
    }
  }

  // Round icon with its name under it: filled when on.
  component IconPick: Item {
    id: pick
    property string icon: ""
    property string label: ""
    property bool on: false
    property bool stop: true
    property bool marked: false
    signal picked()
    function press() { picked() }
    Ring { shown: pick.marked }
    height: pickCircle.height + Style.spaceReal(6) + pickLabel.implicitHeight
    opacity: enabled ? 1 : 0.35
    Rectangle {
      id: pickCircle
      anchors.horizontalCenter: parent.horizontalCenter
      width: Style.spaceReal(44); height: width; radius: width / 2
      color: pick.on ? Util.alpha(Commons.Color.popups.text, 0.92)
                     : Util.alpha(Commons.Color.popups.text, pickArea.containsMouse ? 0.14 : 0.08)
      Behavior on color { ColorAnimation { duration: Style.duration(140) } }
      Txt {
        anchors.centerIn: parent
        text: pick.icon
        font.pixelSize: Style.font.heading
        color: pick.on ? Commons.Color.popups.background : Util.alpha(Commons.Color.popups.text, 0.85)
      }
    }
    Txt {
      id: pickLabel
      anchors.top: pickCircle.bottom
      anchors.topMargin: Style.spaceReal(6)
      width: parent.width
      horizontalAlignment: Text.AlignHCenter
      elide: Text.ElideRight
      text: pick.label
      font.pixelSize: Style.font.bodySmall
      font.weight: pick.on ? Font.DemiBold : Font.Normal
      strength: pick.on ? 1 : 0.74
    }
    MouseArea {
      id: pickArea
      anchors.fill: parent
      hoverEnabled: true
      cursorShape: Qt.PointingHandCursor
      onClicked: pick.picked()
    }
  }

  component DeviceList: Column {
    id: dl
    property var devices: []
    property string current: ""
    signal picked(string name)
    visible: devices.length > 1
    width: parent ? parent.width : 0
    Repeater {
      model: dl.devices.length
      Rectangle {
        id: dlRow
        required property int index
        readonly property var device: dl.devices[index] || null
        readonly property bool on: device !== null && String(device.name) === dl.current
        property bool stop: true
        function press() { dl.picked(String(device.name)) }
        width: dl.width
        height: Style.spaceReal(30)
        radius: Style.spaceReal(6)
        color: Util.alpha(page.ink, dlArea.containsMouse ? 0.08 : 0)
        Ring { shown: page.cursor === dlRow; anchors.margins: 0 }
        Txt {
          anchors.verticalCenter: parent.verticalCenter
          width: parent.width - Style.spaceReal(30)
          elide: Text.ElideRight
          text: dlRow.device ? page.hub.sinkLabel(dlRow.device) : ""
          strength: dlRow.on ? 1 : 0.74
          font.weight: dlRow.on ? Font.DemiBold : Font.Normal
        }
        Txt { visible: dlRow.on; anchors.right: parent.right; anchors.verticalCenter: parent.verticalCenter; text: "\u{F012C}" }
        MouseArea { id: dlArea; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor; onClicked: dlRow.press() }
      }
    }
  }

  // On or off, as one of a few side by side.
  component Pill: Rectangle {
    id: pill
    property alias label: pillText.text
    property bool on: false
    property bool stop: true
    property bool marked: false
    function press() { flipped(!on) }
    Ring { shown: pill.marked; radius: pill.radius + Style.spaceReal(4) }
    signal flipped(bool to)
    height: Style.spaceReal(34)
    radius: height / 2
    color: Util.alpha(Commons.Color.popups.text, on ? 0.92 : pillArea.containsMouse ? 0.14 : 0.08)
    Behavior on color { ColorAnimation { duration: Style.duration(140) } }
    Txt {
      id: pillText
      anchors.centerIn: parent
      font.pixelSize: Style.font.bodySmall
      font.weight: pill.on ? Font.DemiBold : Font.Normal
      color: pill.on ? Commons.Color.popups.background : Util.alpha(Commons.Color.popups.text, 0.8)
    }
    MouseArea {
      id: pillArea
      anchors.fill: parent
      hoverEnabled: true
      cursorShape: Qt.PointingHandCursor
      onClicked: pill.flipped(!pill.on)
    }
  }

  // Follows the finger while dragged and the system otherwise.
  component Slide: Item {
    id: sl
    property real value: 0
    property real from: 0
    property real to: 100
    property real step: 1
    property bool warm: false
    property bool dim: false
    property real held: 0
    property bool stop: true
    property bool slides: true
    property bool marked: false
    signal moved(real v)
    function nudge(d) { held = value; set(value + d * Math.max(step, (to - from) / 20)) }
    Ring { shown: sl.marked }
    readonly property real shown: slArea.pressed ? held : value
    readonly property real share: Math.max(0, Math.min(1, (shown - from) / (to - from)))
    height: Style.spaceReal(24)
    Rectangle {
      id: slTrack
      anchors.verticalCenter: parent.verticalCenter
      width: parent.width
      height: Style.spaceReal(4)
      radius: height / 2
      color: Util.alpha(Commons.Color.popups.text, 0.14)
      gradient: sl.warm ? slWarm : null
      border.width: sl.warm ? 1 : 0
      border.color: Util.alpha(Commons.Color.popups.text, 0.25)
      Gradient {
        id: slWarm
        orientation: Gradient.Horizontal
        GradientStop { position: 0; color: "#ff9a45" }
        GradientStop { position: 0.6; color: "#ffdcb0" }
        GradientStop { position: 1; color: "#f2f5ff" }
      }
      Rectangle {
        visible: !sl.warm
        height: parent.height
        radius: parent.radius
        width: slKnob.x + slKnob.width / 2
        color: Util.alpha(Commons.Color.popups.text, sl.dim ? 0.3 : 0.85)
      }
    }
    Rectangle {
      id: slKnob
      anchors.verticalCenter: parent.verticalCenter
      width: Style.spaceReal(16); height: width; radius: width / 2
      x: sl.share * (sl.width - width)
      color: Commons.Color.popups.text
      scale: slArea.pressed ? 1.15 : slArea.containsMouse ? 1.08 : 1
      Behavior on scale { NumberAnimation { duration: Style.duration(100) } }
    }
    function set(v) {
      var s = Math.max(from, Math.min(to, from + Math.round((v - from) / step) * step))
      if (s === held) return
      held = s
      moved(s)
    }
    MouseArea {
      id: slArea
      anchors.fill: parent
      hoverEnabled: true
      cursorShape: Qt.PointingHandCursor
      preventStealing: true
      function at(x) { return sl.from + (x - slKnob.width / 2) / (sl.width - slKnob.width) * (sl.to - sl.from) }
      onPressed: function (m) { sl.held = NaN; sl.set(at(m.x)) }
      onPositionChanged: function (m) { if (pressed) sl.set(at(m.x)) }
    }
  }

  // Icon (a mute button where that makes sense), slider and value on one line.
  component LevelRow: Item {
    id: lv
    property string icon: ""
    property string valueText: ""
    property string name: "" // shown where no heading says it
    property bool clickable: false
    property alias value: lvSlide.value
    property alias from: lvSlide.from
    property alias step: lvSlide.step
    property alias dim: lvSlide.dim
    property Item cursor: null
    signal moved(real v)
    signal iconClicked()
    width: parent ? parent.width : 0
    height: Style.spaceReal(32)
    Rectangle {
      id: lvIcon
      x: -Style.spaceReal(6)
      width: Style.spaceReal(32); height: width; radius: width / 2
      color: Util.alpha(Commons.Color.popups.text, lvArea.containsMouse && lv.clickable ? 0.12 : 0)
      Txt { anchors.centerIn: parent; text: lv.icon; font.pixelSize: Style.font.heading; strength: lv.dim ? 0.45 : 0.9 }
      MouseArea {
        id: lvArea
        anchors.fill: parent
        enabled: lv.clickable
        hoverEnabled: true
        cursorShape: Qt.PointingHandCursor
        onClicked: lv.iconClicked()
      }
    }
    Txt {
      id: lvName
      anchors.left: lvIcon.right
      anchors.leftMargin: Style.spaceReal(6)
      anchors.verticalCenter: parent.verticalCenter
      width: lv.name === "" ? 0 : Style.spaceReal(84)
      text: lv.name
    }
    Slide {
      id: lvSlide
      marked: lv.cursor === lvSlide
      function press() { if (lv.clickable) lv.iconClicked() }
      anchors.left: lvName.right
      anchors.right: lvValue.left
      anchors.rightMargin: Style.spaceReal(12)
      anchors.verticalCenter: parent.verticalCenter
      onMoved: function (v) { lv.moved(v) }
    }
    Txt {
      id: lvValue
      anchors.right: parent.right
      anchors.verticalCenter: parent.verticalCenter
      width: Style.spaceReal(56)
      horizontalAlignment: Text.AlignRight
      text: lv.valueText
      strength: 0.75
    }
  }

  component Reading: Item {
    property alias label: rdLabel.text
    property string value: ""
    property bool warn: false
    property string warning: page.t("hot")
    height: Style.spaceReal(26)
    Txt { id: rdLabel; anchors.verticalCenter: parent.verticalCenter; strength: 0.74 }
    Txt {
      id: rdValue
      anchors.right: parent.right
      anchors.verticalCenter: parent.verticalCenter
      text: parent.value + (parent.warn ? " · " + parent.warning : "")
      font.weight: parent.warn ? Font.DemiBold : Font.Normal
      color: !parent.warn ? Commons.Color.popups.text : Commons.Color.popups.background.hslLightness < 0.5 ? "#ffb340" : "#9a5200"
    }
  }

  // ------------------------------------------------------- rows used twice
  component BrightnessRow: LevelRow {
    cursor: page.cursor
    icon: "\u{F00E0}"
    from: 4
    value: page.hub.shownBrightnessPct
    valueText: page.pct(page.hub.shownBrightnessPct)
    onMoved: function (v) { page.hub.setBrightness(v) }
  }
  component VolumeRow: LevelRow {
    cursor: page.cursor
    icon: page.hub.liveSpeakerMuted ? "\u{F075F}" : page.hub.liveVolumePct < 35 ? "\u{F057F}" : "\u{F057E}"
    clickable: true
    dim: page.hub.liveSpeakerMuted
    value: page.hub.liveVolumePct
    valueText: page.hub.liveSpeakerMuted ? page.t("muted") : page.pct(page.hub.liveVolumePct)
    onMoved: function (v) { page.hub.setSpeakerVolume(v) }
    onIconClicked: page.hub.toggleSpeakerMute()
  }
  component MicRow: LevelRow {
    cursor: page.cursor
    icon: page.hub.liveMicMuted ? "\u{F036D}" : "\u{F036C}"
    clickable: true
    dim: page.hub.liveMicMuted
    value: page.hub.liveMicPct
    valueText: page.hub.liveMicMuted ? page.t("muted") : page.pct(page.hub.liveMicPct)
    onMoved: function (v) { page.hub.setMicVolume(v) }
    onIconClicked: page.hub.toggleMicMute()
  }

  // -------------------------------------------------------------- header
  Column {
    width: parent.width
    spacing: Style.spaceReal(14)
    Item {
      width: parent.width
      height: titleText.implicitHeight
      Txt { id: titleText; text: page.t("title"); font.pixelSize: Style.font.title; font.weight: Font.Bold }
      Txt {
        anchors.right: parent.right
        anchors.verticalCenter: parent.verticalCenter
        strength: 0.7
        visible: page.has(page.info.bat_pct)
        text: page.t(page.info.bat_status === "Charging" ? "bat.charging" : page.info.ac ? "bat.plugged" : "bat.onBattery")
              .arg(page.pct(page.info.bat_pct)) + page.timeLeft(page.hub.batteryMinutes)
      }
    }
    Choice {
      cursor: page.cursor
      current: page.view
      items: [
        { key: "overview", label: page.t("tab.overview") },
        { key: "audio",    label: page.t("tab.audio") },
        { key: "display",  label: page.t("tab.display") },
        { key: "hardware", label: page.t("tab.hardware") }
      ]
      onChosen: function (k) { page.hub.view = k }
    }
  }

  // ------------------------------------------------------------ overview
  Column {
    visible: page.view === "overview"
    width: parent.width
    spacing: Style.spaceReal(22)

    Column {
      width: parent.width
      spacing: Style.spaceReal(12)
      Head {
        text: page.t("perf.title")
        value: page.has(page.watts) ? page.t("perf.now").arg(page.num(page.watts)) : ""
      }
      Row {
        width: parent.width
        Repeater {
          model: [["saver", "\u{F032A}"], ["quiet", "\u{F0594}"], ["smart", "\u{F0068}"], ["turbo", "\u{F04C5}"], ["extreme", "\u{F0238}"]]
          IconPick {
            id: pickItem1
            marked: page.cursor === pickItem1
            required property var modelData
            readonly property string key: modelData[0]
            width: parent.width / 5
            icon: modelData[1]
            label: page.t("perf." + key)
            on: page.info.perf_ui === key
            enabled: page.info.has_driver && (key !== "extreme" || page.info.high_ac)
            onPicked: page.hub.runAction(["perf", key], { perf: key, perf_ui: key })
          }
        }
      }
      Note {
        width: parent.width
        horizontalAlignment: Text.AlignHCenter
        text: !page.info.has_driver ? page.t("perf.noDriver")
              : page.t("perf." + page.info.perf_ui + ".note")
                + (page.info.high_ac || page.info.perf_ui === "extreme" ? "" : " " + page.t("perf.extremeNeeds"))
      }
    }

    Column {
      width: parent.width
      spacing: Style.spaceReal(8)
      BrightnessRow { name: page.t("brightness") }
      VolumeRow { name: page.t("output") }
      MicRow { name: page.t("mic") }
    }

    Grid {
      width: parent.width
      columns: 6
      Repeater {
        model: [["dolby", "\u{F04C3}"], ["auto_brightness", "\u{F00DE}"], ["true_tone", "\u{F0599}"],
                ["eye_care", "\u{F0208}"], ["touchpad_on", "\u{F07F8}"], ["stay_awake", "\u{F0176}"]]
        IconPick {
          id: quick
          required property var modelData
          readonly property string key: modelData[0]
          marked: page.cursor === quick
          width: parent.width / 6
          icon: modelData[1]
          label: page.t("quick." + key)
          on: key === "dolby" ? page.info.audio_mode !== "off" : !!page.info[key]
          enabled: page.info.has_ambient || (key !== "auto_brightness" && key !== "true_tone")
          onPicked: {
            if (key === "dolby") page.hub.setDolby(!on)
            else if (key === "touchpad_on") page.hub.flip("touchpad", key)
            else if (key === "stay_awake") page.hub.flip("stay-awake", key)
            else page.hub.setAmbient(key, !on)
            if (key === "touchpad_on") page.cursor = quick
          }
        }
      }
    }
    Note {
      visible: page.info.touchpad_on === false
      width: parent.width
      horizontalAlignment: Text.AlignHCenter
      text: page.t("touchpad.off")
    }
  }

  // --------------------------------------------------------------- sound
  Column {
    id: sound
    visible: page.view === "audio"
    width: parent.width
    spacing: Style.spaceReal(20)
    readonly property bool dolbyOn: page.info.audio_mode !== "off"
    readonly property bool usable: dolbyOn && page.hub.liveOnSpeakers && page.hub.dolbyRunning
    readonly property bool personal: playing === "personal"
    readonly property string playing: page.info.audio_playing_mode || page.info.audio_mode

    Column {
      width: parent.width
      spacing: Style.spaceReal(14)
      SwitchRow {
        id: row3
        marked: page.cursor === row3
        label: "Dolby"
        note: !sound.dolbyOn ? page.t("dolby.off")
              : !page.hub.liveOnSpeakers ? page.t("dolby.external")
              : page.t(page.hub.dolbyRunning ? "dolby.on" : "dolby.stopped")
        on: sound.dolbyOn
        onFlipped: function (to) { page.hub.setDolby(to) }
      }
      Row {
        width: parent.width
        enabled: sound.usable
        Repeater {
          model: [
            { key: "dynamic",  icon: "\u{F0068}" },
            { key: "movie",    icon: "\u{F0381}" },
            { key: "music",    icon: "\u{F075A}" },
            { key: "game",     icon: "\u{F0297}" },
            { key: "voice",    icon: "\u{F05CB}" },
            { key: "course",   icon: "\u{F0474}" },
            { key: "personal", icon: "\u{F0004}" }
          ]
          IconPick {
            id: pickItem4
            marked: page.cursor === pickItem4
            required property var modelData
            width: parent.width / 7
            icon: modelData.icon
            label: page.t("mode." + modelData.key)
            on: sound.dolbyOn && sound.playing === modelData.key
            onPicked: page.hub.runAction(["audio", modelData.key], { audio_mode: modelData.key, audio_playing_mode: modelData.key })
          }
        }
      }
      Note {
        visible: sound.usable
        width: parent.width
        horizontalAlignment: Text.AlignHCenter
        text: sound.playing !== page.info.audio_mode
              ? page.t("mode.autoNow").arg(page.t("mode." + sound.playing)).arg(page.t("mode." + page.info.audio_mode))
              : sound.dolbyOn ? page.t("mode." + page.info.audio_mode + ".note") : ""
      }
    }

    // The fixed modes: a choice of character, and the curve it gives.
    Column {
      visible: sound.usable && !sound.personal
      width: parent.width
      spacing: Style.spaceReal(10)
      Head { text: page.t(page.info.audio_tone ? "tone.title" : "tone.shape") }
      Choice {
        cursor: page.cursor
        visible: !!page.info.audio_tone
        current: page.info.audio_tone || ""
        items: ["detailed", "balanced", "warm", "off"].map(function (k) { return { key: k, label: page.t("tone." + k) } })
        onChosen: function (k) { page.hub.runAction(["audio-tone", k], { audio_tone: k }) }
      }
      Item {
        visible: curve.pts.length > 1
        width: parent.width
        height: Style.spaceReal(74)
        Canvas {
          id: curve
          width: parent.width
          height: parent.height - Style.spaceReal(18)
          property var pts: page.info.audio_curve || []
          property color line: page.ink
          onPtsChanged: requestPaint()
          onWidthChanged: requestPaint()
          onLineChanged: requestPaint()
          onPaint: {
            var c = getContext("2d")
            c.reset()
            if (pts.length < 2) return
            var lo = Math.min.apply(null, pts.concat([-2])), hi = Math.max.apply(null, pts.concat([10]))
            var x = function (i) { return i / (pts.length - 1) * width }
            var y = function (v) { return 2 + (hi - v) / (hi - lo) * (height - 4) }
            c.beginPath()
            c.moveTo(0, y(pts[0]))
            for (var i = 1; i < pts.length; i++) {
              var m = (x(i - 1) + x(i)) / 2
              c.bezierCurveTo(m, y(pts[i - 1]), m, y(pts[i]), x(i), y(pts[i]))
            }
            c.strokeStyle = Util.alpha(line, 0.75)
            c.lineWidth = 2
            c.stroke()
            c.lineTo(width, height); c.lineTo(0, height); c.closePath()
            c.fillStyle = Util.alpha(line, 0.07)
            c.fill()
          }
        }
        Note { anchors.bottom: parent.bottom; text: page.t("bass") }
        Note { anchors.bottom: parent.bottom; anchors.horizontalCenter: parent.horizontalCenter; text: page.t("mid") }
        Note { anchors.bottom: parent.bottom; anchors.right: parent.right; text: page.t("treble") }
      }
    }

    // Personal: three of your own, each with an equaliser and three switches.
    Column {
      visible: sound.usable && sound.personal
      width: parent.width
      spacing: Style.spaceReal(14)
      Choice {
        cursor: page.cursor
        current: String(page.info.audio_slot || 1)
        items: ["1", "2", "3"].map(function (k) { return { key: k, label: page.t("slot").arg(k) } })
        onChosen: function (k) { page.hub.runAction(["audio-slot", k], { audio_slot: Number(k), audio_eq: null }) }
      }
      Item {
        id: eq
        width: parent.width
        height: Style.spaceReal(168)
        readonly property var bands: ["32 Hz", "64 Hz", "125 Hz", "250 Hz", "500 Hz", "1 kHz", "2 kHz", "4 kHz", "8 kHz", "16 kHz"]
        property var held: []
        property int dragging: -1
        // Empty until the chosen slot's own values have arrived.
        enabled: page.slotReady
        opacity: enabled ? 1 : 0.4
        readonly property var gains: dragging >= 0 ? held : (page.info.audio_eq || [])
        readonly property real inset: Style.spaceReal(44)
        readonly property real bandWidth: (width - inset) / 10
        readonly property real travel: height - Style.spaceReal(22)
        function yOf(db) { return Style.spaceReal(8) + (12 - db) / 24 * (travel - Style.spaceReal(16)) }
        function set(i, db) {
          var g = gains.slice()
          while (g.length < 10) g.push(0)
          var v = Math.max(-12, Math.min(12, Math.round(db * 2) / 2))
          if (g[i] === v) return
          g[i] = v
          held = g
          page.before = null
          page.hub.runAction(["audio-eq"].concat(g.map(String)), { audio_eq: g })
        }
        Repeater {
          model: [12, 0, -12]
          Item {
            required property int modelData
            y: eq.yOf(modelData)
            width: eq.width
            Note { anchors.verticalCenter: parent.verticalCenter; font.pixelSize: Style.font.caption; text: page.hub.fmtDb(modelData) }
            Rectangle { x: eq.inset; width: parent.width - x; height: 1; color: Util.alpha(page.ink, modelData === 0 ? 0.2 : 0.07) }
          }
        }
        Repeater {
          model: eq.bands
          Item {
            id: band
            required property int index
            required property string modelData
            readonly property real gain: Number(eq.gains[index] || 0)
            property bool stop: true
            property bool grabs: true
            function nudge(d) { eq.set(index, gain + d * 0.5) }
            Ring { shown: page.cursor === band; anchors.margins: 0; color: Util.alpha(page.ink, page.grabbed ? 0.14 : 0) }
            Repeater {
              model: page.grabbed && page.cursor === band ? ["\u{F0143}", "\u{F0140}"] : []
              Txt {
                required property int index
                required property string modelData
                anchors.horizontalCenter: parent.horizontalCenter
                y: index === 0 ? -implicitHeight - Style.spaceReal(1) : eq.yOf(-12) + Style.spaceReal(1)
                text: modelData
              }
            }
            x: eq.inset + index * eq.bandWidth
            width: eq.bandWidth
            height: eq.height
            Rectangle {
              anchors.horizontalCenter: parent.horizontalCenter
              y: eq.yOf(12)
              width: Style.spaceReal(4); height: eq.yOf(-12) - y; radius: width / 2
              color: Util.alpha(page.ink, 0.12)
            }
            Rectangle {
              anchors.horizontalCenter: parent.horizontalCenter
              y: Math.min(eq.yOf(0), eq.yOf(band.gain))
              width: Style.spaceReal(4); height: Math.abs(eq.yOf(0) - eq.yOf(band.gain)); radius: width / 2
              color: Util.alpha(page.ink, 0.85)
            }
            Rectangle {
              anchors.horizontalCenter: parent.horizontalCenter
              y: eq.yOf(band.gain) - height / 2
              width: Style.spaceReal(16); height: width; radius: width / 2
              color: page.ink
            }
            Txt {
              visible: eq.dragging === band.index || page.cursor === band || bandArea.containsMouse
              anchors.horizontalCenter: parent.horizontalCenter
              y: eq.yOf(band.gain) + (band.gain > 9 ? Style.spaceReal(12) : -Style.spaceReal(12) - implicitHeight)
              text: page.hub.fmtDb(band.gain)
              font.weight: Font.DemiBold
            }
            Note { anchors.horizontalCenter: parent.horizontalCenter; anchors.bottom: parent.bottom; text: band.modelData; font.pixelSize: Style.font.caption }
            // Drag from where the knob is; a click alone changes nothing.
            MouseArea {
              id: bandArea
              property real startY: 0
              property real startGain: 0
              width: parent.width
              height: eq.yOf(-12) + Style.spaceReal(8)
              hoverEnabled: true
              cursorShape: Qt.PointingHandCursor
              preventStealing: true
              onPressed: function (m) { startY = m.y; startGain = band.gain; eq.held = eq.gains.slice() }
              onPositionChanged: function (m) {
                if (!pressed || (eq.dragging < 0 && Math.abs(m.y - startY) < Style.spaceReal(3))) return
                eq.dragging = band.index
                eq.set(band.index, startGain - (m.y - startY) / (eq.yOf(-12) - eq.yOf(12)) * 24)
              }
              onReleased: eq.dragging = -1
              onCanceled: eq.dragging = -1
              onDoubleClicked: eq.set(band.index, 0)
            }
          }
        }
      }
      Row {
        width: parent.width
        spacing: Style.spaceReal(8)
        Repeater {
          model: ["surround", "dialogue", "leveler"]
          Pill {
            id: pillItem5
            marked: page.cursor === pillItem5
            required property string modelData
            width: (parent.width - parent.spacing * 2) / 3
            label: page.t(modelData)
            enabled: page.slotReady
            opacity: enabled ? 1 : 0.4
            on: !!page.info["audio_" + modelData]
            onFlipped: function (to) { page.before = null; page.hub.setSoundSwitch(modelData, to) }
          }
        }
      }
      Txt {
        id: reset
        property bool stop: true
        enabled: page.slotReady
        opacity: enabled ? 1 : 0.4
        function press() {
          if (page.before) { page.undoReset(); return }
          page.before = { eq: page.info.audio_eq, surround: page.info.audio_surround, dialogue: page.info.audio_dialogue, leveler: page.info.audio_leveler }
          page.hub.runAction(["audio-reset"], { audio_eq: null })
        }
        anchors.horizontalCenter: parent.horizontalCenter
        text: page.t(page.before ? "undo" : "reset")
        strength: resetArea.containsMouse ? 1 : 0.74
        Ring { shown: page.cursor === reset }
        MouseArea {
          id: resetArea
          anchors.fill: parent
          anchors.margins: -Style.spaceReal(6)
          hoverEnabled: true
          cursorShape: Qt.PointingHandCursor
          onClicked: reset.press()
        }
      }
    }

    SwitchRow {
      id: row6
      marked: page.cursor === row6
      visible: sound.usable
      label: page.t("autoMode"); note: page.t("autoMode.note")
      on: !!page.info.audio_auto
      onFlipped: function (to) { page.hub.runAction(["audio-auto", to ? "1" : "0"], { audio_auto: to }) }
    }

    Column {
      width: parent.width
      spacing: Style.spaceReal(8)
      Head { text: page.t("output"); value: page.only(page.hub.pwOutputDevices) }
      DeviceList { devices: page.hub.pwOutputDevices; current: page.hub.currentOutput; onPicked: function (n) { page.hub.selectOutput(n) } }
      VolumeRow {}
    }
    Column {
      width: parent.width
      spacing: Style.spaceReal(8)
      Head { text: page.t("mic"); value: page.only(page.hub.pwMicDevices) }
      DeviceList { devices: page.hub.pwMicDevices; current: page.hub.currentMic; onPicked: function (n) { page.hub.selectMic(n) } }
      MicRow {}
      SwitchRow {
        id: row7
        marked: page.cursor === row7
        label: page.t("noise"); note: page.t("noise.note")
        on: !!page.info.ai_mic
        onFlipped: function (to) { page.hub.runAction(["ai-mic", to ? "1" : "0"], { ai_mic: to }) }
      }
      SwitchRow {
        id: callRow
        marked: page.cursor === callRow
        visible: page.info.call_clean !== undefined
        label: page.t("callNoise"); note: page.t("callNoise.note")
        on: !!page.info.call_clean
        onFlipped: function (to) { page.hub.runAction(["call-clean", to ? "1" : "0"], { call_clean: to }) }
      }
    }
  }

  // ------------------------------------------------------------- display
  Column {
    visible: page.view === "display"
    width: parent.width
    spacing: Style.spaceReal(22)

    Column {
      width: parent.width
      spacing: Style.spaceReal(8)
      Head { text: page.t("brightness") }
      BrightnessRow {}
      SwitchRow {
        id: row8
        marked: page.cursor === row8
        enabled: page.info.has_ambient
        label: page.t("autoBrightness"); note: page.t(page.info.has_ambient ? "autoBrightness.note" : "noSensor")
        on: page.info.auto_brightness
        onFlipped: function (to) { page.hub.setAmbient("auto_brightness", to) }
      }
    }

    Column {
      width: parent.width
      spacing: Style.spaceReal(10)
      Head { text: page.t("color") }
      Choice {
        cursor: page.cursor
        current: page.info.display_color === "edid" ? "edid" : "vivid"
        items: [{ key: "vivid", label: page.t("color.vivid") }, { key: "edid", label: page.t("color.edid") }]
        onChosen: function (k) { page.hub.runAction(["display-color", k], { display_color: k }) }
      }
      Note { width: parent.width; text: page.t(page.info.display_color === "edid" ? "color.edid.note" : "color.vivid.note") }
    }

    Column {
      width: parent.width
      spacing: Style.spaceReal(8)
      id: warmth
      readonly property int kelvin: page.hub.heldWarmth || page.info.manual_temp || page.info.applied_k || 6500
      Head { text: page.t("warmth"); value: page.t(warmth.kelvin >= 6450 ? "warmth.none" : warmth.kelvin >= 5000 ? "warmth.little" : warmth.kelvin >= 3800 ? "warmth.warm" : "warmth.very") }
      Slide {
        id: warmSlide9
        marked: page.cursor === warmSlide9
        width: parent.width
        warm: true
        from: 3000; to: 6500; step: 100
        value: warmth.kelvin
        onMoved: function (k) { page.hub.setWarmth(k) }
      }
      SwitchRow {
        id: row10
        marked: page.cursor === row10
        enabled: page.info.has_ambient
        label: page.t("trueTone"); note: page.t(page.info.has_ambient ? "trueTone.note" : "noSensor")
        on: page.info.true_tone
        onFlipped: function (to) { page.hub.setAmbient("true_tone", to) }
      }
      SwitchRow {
        id: row11
        marked: page.cursor === row11
        label: page.t("eyeCare"); note: page.t("eyeCare.note")
        on: page.info.eye_care
        onFlipped: function (to) { page.hub.setAmbient("eye_care", to) }
      }
    }

    Column {
      width: parent.width
      spacing: Style.spaceReal(10)
      Head { text: page.t("hz") }
      Choice {
        cursor: page.cursor
        current: String(page.info.display_hz)
        items: page.withCurrent([120, 165], page.info.display_hz, function (n) { return page.num(n) })
        onChosen: function (k) { page.hub.runAction(["display-hz", k], { display_hz: Number(k) }) }
      }
    }
    Column {
      width: parent.width
      spacing: Style.spaceReal(10)
      Head { text: page.t("vrr") }
      Choice {
        cursor: page.cursor
        current: String(page.info.display_vrr)
        items: [{ key: "0", label: page.t("off") }, { key: "2", label: page.t("vrr.full") }, { key: "1", label: page.t("vrr.always") }]
        onChosen: function (k) { page.hub.runAction(["display-vrr", k], { display_vrr: Number(k) }) }
      }
      Note { width: parent.width; text: page.t("vrr.note") }
    }
  }

  // ------------------------------------------------------------- machine
  Column {
    visible: page.view === "hardware"
    width: parent.width
    spacing: Style.spaceReal(22)

    Column {
      width: parent.width
      spacing: Style.spaceReal(8)
      Head {
        text: page.t("battery")
        value: page.has(page.info.bat_health_pct) ? page.t("health").arg(page.pct(page.info.bat_health_pct)) : ""
      }
      Note { width: parent.width; text: page.t("limit") }
      Choice {
        cursor: page.cursor
        current: String(page.info.charge_limit)
        items: page.withCurrent([60, 70, 80, 90, 100], page.info.charge_limit, page.pct)
        onChosen: function (k) { page.hub.runAction(["charge-limit", k], { charge_limit: Number(k), top_up_once: false }) }
      }
      SwitchRow {
        id: row12
        marked: page.cursor === row12
        enabled: page.info.top_up_once || page.info.charge_limit < 100
        label: page.t("topUp"); note: enabled ? page.t("topUp.note").arg(page.pct(page.info.charge_limit)) : page.t("topUp.none")
        on: page.info.top_up_once
        onFlipped: function (to) { page.hub.runAction(["top-up-once", to ? "1" : "0"], { top_up_once: to }) }
      }
      SwitchRow {
        id: row13
        marked: page.cursor === row13
        label: page.t("autoAc"); note: page.t("autoAc.note")
        on: page.info.auto_ac_profile
        onFlipped: function (to) { page.hub.runAction(["auto-ac", to ? "1" : "0"], { auto_ac_profile: to }) }
      }
    }

    Column {
      width: parent.width
      spacing: Style.spaceReal(8)
      Head { text: page.t("now") }
      Grid {
        width: parent.width
        columns: 2
        columnSpacing: Style.spaceReal(36)
        readonly property real cell: (width - columnSpacing) / 2
        Reading { width: parent.cell; visible: page.has(page.watts); label: page.t("power"); value: page.num(page.watts) + " W" }
        Reading { width: parent.cell; visible: page.info.charge_w > 2; label: page.t("charging"); value: page.num(page.info.charge_w) + " W" }
        Reading { width: parent.cell; visible: page.has(page.info.cpu_temp); label: page.t("cpu"); warn: page.info.cpu_temp >= 90; value: page.degrees(page.info.cpu_temp) }
        Reading {
          width: parent.cell; visible: page.has(page.info.ram_used_gb); label: page.t("memory"); warn: page.info.ram_pct >= 90; warning: page.t("full")
          value: page.t("memory.of").arg(page.num(page.info.ram_used_gb)).arg(page.num(page.info.ram_total_gb))
        }
        Reading { width: parent.cell; visible: page.has(page.info.nvme1_temp); label: page.t("disk").arg(1); warn: page.info.nvme1_temp >= 75; value: page.degrees(page.info.nvme1_temp) }
        Reading { width: parent.cell; visible: page.has(page.info.nvme2_temp); label: page.t("disk").arg(2); warn: page.info.nvme2_temp >= 75; value: page.degrees(page.info.nvme2_temp) }
        Reading { width: parent.cell; visible: page.has(page.info.wifi_temp); label: page.t("wifi"); warn: page.info.wifi_temp >= 85; value: page.degrees(page.info.wifi_temp) }
      }
    }
  }
}
