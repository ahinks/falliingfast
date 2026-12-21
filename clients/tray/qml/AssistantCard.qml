// One assistant: its task, its status, what it said last, how many requests
// wait behind it, Stop and ×. The assistants' side sends every word; this
// only lays them out.
import QtQuick
import QtQuick.Layouts

Rectangle {
    id: card

    property Theme theme: Theme {}
    required property int aid
    required property int number
    required property string title
    required property string status
    // idle, running, approval, waiting, done, stopped, failed, disconnected
    required property string tone
    required property string detail
    required property int queued
    required property bool busy
    required property bool closable
    // No model planned its last task.
    required property bool instant
    // With more than one card, each shows its number (as its drop does).
    property bool numbered: false

    signal stopRequested
    signal closeRequested
    signal hoverChanged(bool hovered)

    readonly property bool onScreen: visible && Window.visibility !== Window.Hidden

    objectName: "card-" + aid
    implicitHeight: column.implicitHeight + 28
    radius: theme.smoked ? 18 : 20
    color: theme.card
    border.width: 1
    border.color: theme.cardRim
    Accessible.role: Accessible.Grouping
    Accessible.name: (numbered ? "Assistant " + number + ", " : "") + title + ", " + status

    HoverHandler {
        id: hover
        onHoveredChanged: card.hoverChanged(hover.hovered)
    }

    ColumnLayout {
        id: column
        anchors.fill: parent
        anchors.margins: 14
        anchors.leftMargin: 16
        spacing: 8

        RowLayout {
            spacing: 8

            Rectangle {
                visible: card.numbered
                implicitWidth: 22
                implicitHeight: 22
                radius: 11
                color: card.theme.badge
                Text {
                    anchors.centerIn: parent
                    text: card.number
                    color: card.theme.badgeText
                    font.pixelSize: 13
                    font.weight: Font.Bold
                }
            }

            Text {
                objectName: "title-" + card.aid
                Layout.fillWidth: true
                text: card.title
                color: card.theme.text
                font.pixelSize: 16
                font.weight: Font.Bold
                // Two lines before it elides: Stop and × leave little room.
                wrapMode: Text.WordWrap
                maximumLineCount: 2
                elide: Text.ElideRight
            }

            CardButton {
                objectName: "stop-" + card.aid
                visible: card.busy
                theme: card.theme
                label: "Stop"
                accessibleName: "Stop assistant " + card.number
                dot: card.theme.stopDot
                onClicked: card.stopRequested()
            }

            CardButton {
                objectName: "close-" + card.aid
                visible: card.closable
                theme: card.theme
                label: "\u00d7"
                accessibleName: "Close assistant " + card.number
                onClicked: card.closeRequested()
            }
        }

        RowLayout {
            spacing: 8

            Rectangle {
                id: dot
                objectName: "dot-" + card.aid
                readonly property bool pulsing: ["running", "approval", "waiting"].indexOf(card.tone) >= 0
                readonly property bool breathing: pulsing && card.onScreen && !card.theme.reduceMotion
                // Waiting for approval breathes slower, at half the depth.
                readonly property bool calm: card.tone !== "running"
                implicitWidth: 8
                implicitHeight: 8
                radius: 4
                color: card.theme.toneColor(card.tone)
                onBreathingChanged: if (!breathing)
                    opacity = 1

                SequentialAnimation on opacity {
                    running: dot.breathing
                    loops: Animation.Infinite
                    NumberAnimation {
                        to: dot.calm ? 0.7 : 0.4
                        duration: dot.calm ? 1400 : 800
                        easing.type: Easing.InOutSine
                    }
                    NumberAnimation {
                        to: 1
                        duration: dot.calm ? 1400 : 800
                        easing.type: Easing.InOutSine
                    }
                }
            }

            Text {
                objectName: "status-" + card.aid
                text: card.status
                color: card.theme.text
                font.pixelSize: 13
                font.weight: Font.DemiBold
            }

            Rectangle {
                objectName: "instant-" + card.aid
                visible: card.instant
                implicitWidth: instantLabel.implicitWidth + 14
                implicitHeight: 20
                radius: 10
                color: card.theme.chip
                border.width: 1
                border.color: card.theme.chipRim
                Accessible.role: Accessible.StaticText
                Accessible.name: "Instant, no model planned it"

                Text {
                    id: instantLabel
                    anchors.centerIn: parent
                    text: "Instant"
                    color: card.theme.chipText
                    font.pixelSize: 11
                    font.weight: Font.DemiBold
                }
            }

            Text {
                objectName: "detail-" + card.aid
                Layout.fillWidth: true
                visible: card.detail !== ""
                text: card.detail
                color: card.theme.textSecondary
                font.pixelSize: 13
                elide: Text.ElideRight
            }

            Item {
                Layout.fillWidth: true
                visible: card.detail === ""
            }

            Rectangle {
                visible: card.queued > 0
                implicitWidth: queuedLabel.implicitWidth + 16
                implicitHeight: 22
                radius: 11
                color: card.theme.chip
                border.width: 1
                border.color: card.theme.chipRim

                Text {
                    id: queuedLabel
                    objectName: "queued-" + card.aid
                    anchors.centerIn: parent
                    text: card.queued + " waiting"
                    color: card.theme.chipText
                    font.pixelSize: 12
                    font.weight: Font.DemiBold
                }
            }
        }
    }
}
