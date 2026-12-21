// The confirm pill: what the brain wants to do, a countdown ring, Approve
// and Cancel. The countdown is the shorter of Settings and the brain's
// `countdown_s`; hovering pauses it; running out answers No, never Yes.
// Screen readers hear the question when the pill appears; while an
// assistive technology is on, the pill waits for the answer instead of
// counting down. The question is never cut short: it wraps to three lines,
// and "Show all" opens the rest.
//
// The pill never takes the keyboard by itself. Given it (`takeKeys`, after
// a tap of push to talk), Approve has the focus: Enter or Space presses the
// focused button, Tab moves between Cancel and Approve, Esc cancels.
import QtQuick
import QtQuick.Layouts
import QtQuick.Shapes

Glass {
    id: pill

    property string summary: ""
    // The assistant's number, shown when several are open.
    property int number: 1
    property bool numbered: false
    // Settings' countdown and the brain's limit, in seconds.
    property real settingSeconds: 10
    property real brainSeconds: 10
    // A screen reader or other assistive technology is on: no countdown.
    property bool assistiveTech: false
    // Asks the platform whether one is on: when the pill appears and at
    // every tick of the countdown, since a screen reader may turn on (or
    // first ask, on Windows) while it counts. Once on, the pill waits.
    property var assistiveCheck: () => false
    // The whole question is shown (after "Show all"), scrolling past this
    // height.
    property bool expanded: false
    property int maxSummaryHeight: 220
    // Buttons under the question (in the popover, which is narrow).
    property bool stacked: false

    // A setting that is not a positive number is the default (10 s).
    readonly property real seconds: {
        const setting = isFinite(settingSeconds) && settingSeconds > 0 ? settingSeconds : 10;
        const limit = isFinite(brainSeconds) ? Math.max(0, brainSeconds) : setting;
        return Math.min(setting, limit);
    }
    property real remaining: seconds
    readonly property bool hovered: hover.hovered
    // Answered (by a button or by running out): nothing more happens.
    property bool done: false

    signal answered(bool approved)

    function answer(approved: bool) {
        if (done)
            return;
        done = true;
        answered(approved);
    }

    compact: true
    radius: Math.min(height / 2, 32)
    implicitWidth: Math.min(640, row.implicitWidth + 24)
    implicitHeight: Math.max(64, row.implicitHeight + 20)
    width: implicitWidth
    height: implicitHeight

    Accessible.role: Accessible.AlertMessage
    Accessible.name: (numbered ? "Assistant " + number + " asks: " : "Falling Fast asks: ") + summary
    Accessible.description: assistiveTech ? "Waiting for your answer. Approve or Cancel." : "Approve or Cancel. No answer in " + Math.ceil(seconds) + " seconds means Cancel."

    // The keyboard is the pill's now: Approve has the focus.
    function takeKeys() {
        approveButton.forceActiveFocus(Qt.OtherFocusReason);
    }

    Keys.onEscapePressed: answer(false)

    function checkAssistiveTech() {
        const ask = assistiveCheck;
        if (!assistiveTech && ask())
            assistiveTech = true;
    }

    Component.onCompleted: {
        checkAssistiveTech();
        pill.Accessible.announce(pill.Accessible.name, Accessible.Assertive);
    }

    HoverHandler {
        id: hover
    }

    // Counts only while the pill is on screen and not hovered: a running
    // countdown is the only timer the pill has.
    Timer {
        id: clock
        property real last: Date.now()
        interval: 50
        repeat: true
        running: pill.visible && !pill.hovered && !pill.done && !pill.assistiveTech
        onRunningChanged: last = Date.now()
        onTriggered: {
            pill.checkAssistiveTech();
            if (pill.assistiveTech)
                return;
            const now = Date.now();
            pill.remaining = Math.max(0, pill.remaining - (now - last) / 1000);
            last = now;
            if (pill.remaining <= 0)
                pill.answer(false);
        }
    }

    GridLayout {
        id: row
        anchors.verticalCenter: parent.verticalCenter
        x: 12
        width: pill.width - 24
        columns: pill.stacked ? 2 : 3
        columnSpacing: 12
        rowSpacing: 10

        // The countdown ring, with the seconds left in it.
        Item {
            objectName: "ring"
            implicitWidth: 40
            implicitHeight: 40
            Accessible.ignored: true

            Shape {
                anchors.fill: parent
                preferredRendererType: Shape.CurveRenderer
                ShapePath {
                    strokeColor: pill.theme.ringTrack
                    strokeWidth: 3
                    fillColor: "transparent"
                    PathAngleArc {
                        centerX: 20
                        centerY: 20
                        radiusX: 17
                        radiusY: 17
                        startAngle: 0
                        sweepAngle: 360
                    }
                }
                ShapePath {
                    strokeColor: pill.theme.ring
                    strokeWidth: 3
                    fillColor: "transparent"
                    capStyle: ShapePath.RoundCap
                    PathAngleArc {
                        centerX: 20
                        centerY: 20
                        radiusX: 17
                        radiusY: 17
                        startAngle: -90
                        sweepAngle: pill.seconds > 0 ? 360 * pill.remaining / pill.seconds : 0
                    }
                }
            }

            Text {
                objectName: "secondsLeft"
                visible: !pill.assistiveTech
                anchors.centerIn: parent
                text: String(Math.ceil(pill.remaining))
                color: pill.theme.text
                font.pixelSize: 13
                font.weight: Font.DemiBold
            }
        }

        ColumnLayout {
            Layout.fillWidth: true
            Layout.maximumWidth: 300
            spacing: 1

            Text {
                objectName: "asks"
                text: (pill.numbered ? "Assistant " + pill.number + " asks" : "Falling Fast asks") + (pill.assistiveTech ? ". Waiting for your answer" : "")
                color: pill.theme.textSecondary
                font.pixelSize: 11
                font.weight: Font.DemiBold
            }

            // The question; when expanded, a long one scrolls.
            Flickable {
                id: summaryView
                objectName: "summaryView"
                Layout.fillWidth: true
                Layout.preferredWidth: Math.min(300, summaryText.implicitWidth)
                Layout.preferredHeight: Math.min(pill.maxSummaryHeight, summaryText.height)
                contentWidth: width
                contentHeight: summaryText.height
                clip: true
                interactive: contentHeight > height
                boundsBehavior: Flickable.StopAtBounds

                Text {
                    id: summaryText
                    objectName: "summary"
                    width: summaryView.width
                    text: pill.summary
                    color: pill.theme.text
                    font.pixelSize: 14
                    font.weight: Font.DemiBold
                    wrapMode: Text.Wrap
                    maximumLineCount: pill.expanded ? 1000 : 3
                    elide: pill.expanded ? Text.ElideNone : Text.ElideRight
                }
            }

            Text {
                objectName: "showAll"
                visible: summaryText.truncated && !pill.expanded
                text: "Show all"
                color: pill.theme.accent
                font.pixelSize: 12
                font.weight: Font.DemiBold
                font.underline: true
                Accessible.role: Accessible.Button
                Accessible.name: "Show all of the question"
                Accessible.onPressAction: pill.expanded = true

                TapHandler {
                    onTapped: pill.expanded = true
                }
            }
        }

        RowLayout {
            Layout.columnSpan: pill.stacked ? 2 : 1
            Layout.alignment: Qt.AlignRight | Qt.AlignVCenter
            spacing: 12

            PillButton {
                id: cancelButton
                objectName: "cancel"
                KeyNavigation.tab: approveButton
                KeyNavigation.backtab: approveButton
                label: "Cancel"
                fill: pill.theme.button
                rim: pill.theme.buttonRim
                focusRim: pill.theme.focus
                textColor: pill.theme.text
                onActivated: pill.answer(false)
            }

            PillButton {
                id: approveButton
                objectName: "approve"
                KeyNavigation.tab: cancelButton
                KeyNavigation.backtab: cancelButton
                label: "Approve"
                fill: pill.theme.approve
                rim: "transparent"
                focusRim: pill.theme.focus
                textColor: pill.theme.approveText
                onActivated: pill.answer(true)
            }
        }
    }

    component PillButton: Rectangle {
        id: button
        property string label
        property color fill
        property color rim
        property color textColor
        property color focusRim: "transparent"
        signal activated

        implicitWidth: caption.implicitWidth + 28
        implicitHeight: 36
        radius: 18
        color: fill
        border.color: activeFocus ? focusRim : rim
        border.width: activeFocus ? 2 : 1
        activeFocusOnTab: true
        Accessible.role: Accessible.Button
        Accessible.name: label
        Accessible.onPressAction: activated()
        Keys.onReturnPressed: activated()
        Keys.onEnterPressed: activated()
        Keys.onSpacePressed: activated()

        Text {
            id: caption
            anchors.centerIn: parent
            text: button.label
            color: button.textColor
            font.pixelSize: 14
            font.weight: Font.DemiBold
        }

        TapHandler {
            onTapped: button.activated()
        }
    }
}
