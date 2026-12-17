// The popover from the tray icon: the task field, the mode switch, the target
// app (Background and Private), and one card per assistant. It shows what the
// assistants' side (ui.rs) sends and asks it for everything through signals;
// no decision is made here.
pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Layouts
import QtQuick.Shapes

Item {
    id: popover

    property Theme theme: Theme {}
    // Cards sorted by assistant id: {aid, number, title, status, tone,
    // detail, queued, busy, closable}. At most three are shown.
    property var cards: []
    property string mode: "dry-run"
    property bool privateMode: false
    property string targetName: ""
    property bool driveConsent: false
    property bool drivePlatform: false
    // A refusal to show (and, from Task 13, to speak), or "".
    property string refusal: ""
    property string headline: "Ready"
    property string headlineTone: "idle"

    signal submitted(string text)
    signal modePicked(string mode)
    signal driveLockedPicked
    signal privateToggled(bool on)
    signal chooseTarget
    signal stopRequested(int aid)
    signal closeRequested(int aid)
    signal cardHovered(int aid, bool hovered)
    signal settingsRequested
    signal talkPressed
    signal talkReleased

    readonly property var captions: ({
            "dry-run": "Plans every click and key. Posts nothing.",
            "guide": "Points and explains. Never clicks or types.",
            "background": "Works inside the target app. Your pointer stays put.",
            "drive": "Takes the pointer and keyboard. Asks before risky steps."
        })

    implicitWidth: 360
    implicitHeight: column.implicitHeight + 36

    // Cards keep their delegate (and its hover) while others come and go.
    onCardsChanged: {
        const list = (cards || []).slice(0, 3);
        for (let i = 0; i < list.length; ++i) {
            let at = i;
            while (at < cardModel.count && cardModel.get(at).aid !== list[i].aid)
                ++at;
            if (at === cardModel.count) {
                cardModel.insert(i, list[i]);
            } else {
                if (at !== i)
                    cardModel.move(at, i, 1);
                cardModel.set(i, list[i]);
            }
        }
        while (cardModel.count > list.length)
            cardModel.remove(list.length);
    }

    ListModel {
        id: cardModel
    }

    Glass {
        id: glass
        objectName: "glass"
        anchors.fill: parent
        theme: popover.theme

        ColumnLayout {
            id: column
            anchors.fill: parent
            anchors.margins: 18
            spacing: 14

            // Mark, name, what is happening, settings.
            RowLayout {
                spacing: 10

                // The mark: the tray icon's drop (icons/tray.svg), drawn here
                // so it takes the look's colour.
                Item {
                    implicitWidth: 24
                    implicitHeight: 24
                    Accessible.ignored: true

                    Shape {
                        width: 64
                        height: 64
                        scale: 24 / 64
                        transformOrigin: Item.TopLeft
                        preferredRendererType: Shape.CurveRenderer
                        ShapePath {
                            strokeWidth: -1
                            fillColor: popover.theme.mark
                            PathSvg {
                                path: "M32 6 C32 6 14 28 14 40 a18 18 0 0 0 36 0 C50 28 32 6 32 6 Z"
                            }
                        }
                        ShapePath {
                            strokeWidth: -1
                            fillColor: Qt.rgba(1, 1, 1, 0.45)
                            PathSvg {
                                path: "M21 38 a4 7 0 1 0 8 0 a4 7 0 1 0 -8 0 Z"
                            }
                        }
                    }
                }

                Text {
                    objectName: "title"
                    Layout.fillWidth: true
                    text: "Freefall"
                    color: popover.theme.text
                    font.pixelSize: 18
                    font.weight: Font.Bold
                    Accessible.role: Accessible.Heading
                }

                Rectangle {
                    implicitWidth: 8
                    implicitHeight: 8
                    radius: 4
                    color: popover.theme.toneColor(popover.headlineTone)
                }

                Text {
                    objectName: "headline"
                    text: popover.headline
                    color: popover.theme.text
                    font.pixelSize: 13
                    font.weight: Font.Medium
                }

                Rectangle {
                    id: settingsButton
                    implicitWidth: 34
                    implicitHeight: 34
                    radius: 17
                    color: popover.theme.button
                    border.width: activeFocus ? 2 : 0
                    border.color: popover.theme.focus
                    activeFocusOnTab: true
                    Accessible.role: Accessible.Button
                    Accessible.name: "Settings"
                    Accessible.onPressAction: popover.settingsRequested()
                    Keys.onSpacePressed: popover.settingsRequested()

                    Shape {
                        anchors.centerIn: parent
                        width: 24
                        height: 24
                        scale: 0.75
                        ShapePath {
                            strokeColor: popover.theme.textSecondary
                            strokeWidth: 1.8
                            fillColor: "transparent"
                            capStyle: ShapePath.RoundCap
                            PathSvg {
                                path: "M 15 12 A 3 3 0 1 1 9 12 A 3 3 0 1 1 15 12 M12 2v3M12 19v3M2 12h3M19 12h3M4.9 4.9l2.1 2.1M17 17l2.1 2.1M4.9 19.1 7 17M17 7l2.1-2.1"
                            }
                        }
                    }

                    TapHandler {
                        onTapped: popover.settingsRequested()
                    }
                }
            }

            // The task field.
            Rectangle {
                Layout.fillWidth: true
                implicitHeight: 54
                radius: 27
                color: popover.theme.field
                border.width: field.activeFocus ? 2 : 1
                border.color: field.activeFocus ? popover.theme.focus : popover.theme.fieldRim

                RowLayout {
                    anchors.fill: parent
                    anchors.leftMargin: 7
                    anchors.rightMargin: 8
                    spacing: 8

                    Rectangle {
                        id: talk
                        implicitWidth: 38
                        implicitHeight: 38
                        radius: 19
                        color: popover.theme.mic
                        border.width: 2
                        border.color: popover.theme.micRing
                        Accessible.role: Accessible.Button
                        Accessible.name: "Hold to talk"

                        Shape {
                            anchors.centerIn: parent
                            width: 24
                            height: 24
                            scale: 0.75
                            ShapePath {
                                strokeColor: popover.theme.micIcon
                                strokeWidth: 2
                                fillColor: "transparent"
                                capStyle: ShapePath.RoundCap
                                PathSvg {
                                    path: "M 12 3 A 3 3 0 0 1 15 6 L 15 11 A 3 3 0 0 1 9 11 L 9 6 A 3 3 0 0 1 12 3 Z M5 11a7 7 0 0 0 14 0M12 18v3"
                                }
                            }
                        }

                        TapHandler {
                            onPressedChanged: pressed ? popover.talkPressed() : popover.talkReleased()
                        }
                    }

                    Item {
                        Layout.fillWidth: true
                        implicitHeight: field.implicitHeight

                        TextInput {
                            id: field
                            objectName: "field"
                            anchors.left: parent.left
                            anchors.right: parent.right
                            anchors.verticalCenter: parent.verticalCenter
                            color: popover.theme.text
                            selectionColor: popover.theme.accent
                            selectedTextColor: "#ffffff"
                            font.pixelSize: 15
                            clip: true
                            focus: true
                            Accessible.role: Accessible.EditableText
                            Accessible.name: "Ask Freefall"
                            onAccepted: {
                                const request = text.trim();
                                if (request === "")
                                    return;
                                popover.submitted(request);
                                clear();
                            }
                        }

                        Text {
                            objectName: "placeholder"
                            anchors.left: parent.left
                            anchors.right: parent.right
                            anchors.verticalCenter: parent.verticalCenter
                            visible: field.text === "" && !field.inputMethodComposing
                            text: "Ask Freefall anything"
                            color: popover.theme.placeholder
                            font.pixelSize: 15
                            elide: Text.ElideRight
                        }
                    }

                    Rectangle {
                        implicitWidth: keys.implicitWidth + 14
                        implicitHeight: 22
                        radius: 7
                        color: popover.theme.chip
                        border.width: 1
                        border.color: popover.theme.chipRim

                        Text {
                            id: keys
                            anchors.centerIn: parent
                            text: "Ctrl Space"
                            color: popover.theme.chipText
                            font.pixelSize: 11
                            font.weight: Font.DemiBold
                        }
                    }
                }
            }

            Text {
                objectName: "refusal"
                Layout.fillWidth: true
                visible: popover.refusal !== ""
                text: popover.refusal
                color: popover.theme.alert
                font.pixelSize: 14
                font.weight: Font.Medium
                wrapMode: Text.WordWrap
                Accessible.role: Accessible.AlertMessage
                Accessible.name: text
            }

            ModeSwitch {
                Layout.fillWidth: true
                theme: popover.theme
                mode: popover.mode
                driveConsent: popover.driveConsent
                drivePlatform: popover.drivePlatform
                onPicked: mode => popover.modePicked(mode)
                onLockedPicked: popover.driveLockedPicked()
            }

            RowLayout {
                spacing: 10
                Layout.topMargin: -4

                Text {
                    objectName: "caption"
                    Layout.fillWidth: true
                    text: popover.captions[popover.mode] || ""
                    color: popover.theme.textSecondary
                    font.pixelSize: 14
                    wrapMode: Text.WordWrap
                }

                Rectangle {
                    id: privateChip
                    objectName: "private"
                    implicitWidth: privateLabel.implicitWidth + 22
                    implicitHeight: 28
                    radius: 14
                    color: popover.privateMode ? popover.theme.segment : popover.theme.chip
                    border.width: activeFocus ? 2 : 1
                    border.color: activeFocus ? popover.theme.focus : popover.theme.chipRim
                    activeFocusOnTab: true
                    Accessible.role: Accessible.CheckBox
                    Accessible.name: "Private"
                    Accessible.description: "Only the chosen app is seen"
                    Accessible.checked: popover.privateMode
                    Accessible.onToggleAction: popover.privateToggled(!popover.privateMode)
                    Keys.onSpacePressed: popover.privateToggled(!popover.privateMode)

                    Text {
                        id: privateLabel
                        anchors.centerIn: parent
                        text: "Private"
                        color: popover.privateMode ? popover.theme.segmentText : popover.theme.chipText
                        font.pixelSize: 13
                        font.weight: Font.DemiBold
                    }

                    TapHandler {
                        onTapped: popover.privateToggled(!popover.privateMode)
                    }
                }
            }

            TargetPicker {
                objectName: "targetPicker"
                Layout.fillWidth: true
                visible: popover.mode === "background" || popover.privateMode
                theme: popover.theme
                targetName: popover.targetName
                onChoose: popover.chooseTarget()
            }

            Rectangle {
                Layout.fillWidth: true
                implicitHeight: 1
                color: popover.theme.divider
            }

            ColumnLayout {
                Layout.fillWidth: true
                spacing: 10

                Repeater {
                    objectName: "cards"
                    model: cardModel

                    delegate: AssistantCard {
                        Layout.fillWidth: true
                        theme: popover.theme
                        numbered: cardModel.count > 1
                        onStopRequested: popover.stopRequested(aid)
                        onCloseRequested: popover.closeRequested(aid)
                        onHoverChanged: hovered => popover.cardHovered(aid, hovered)
                    }
                }
            }
        }
    }
}
