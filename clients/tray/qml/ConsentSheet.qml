// Drive's consent, asked the first time Drive is picked: what Drive does,
// how to stop it on this desktop, and that risky steps still ask. It only
// asks (`accepted`, `declined`); the assistants' side saves the answer.
// It sits on the popover's glass in place of its content, so its text has
// the glass's contrast.
pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Layouts

Item {
    id: sheet

    property Theme theme: Theme {}
    // Windows and X11: typing stops Drive. Wayland hides the keyboard from
    // apps, so only the pointer and Super+Esc do.
    property bool typingStopsDrive: true

    readonly property string howToStop: typingStopsDrive ? "To stop it, move the mouse, type, or press Esc twice." : "To stop it, move the mouse or press Super+Esc. Typing does not stop Drive on this desktop."

    signal accepted
    signal declined

    implicitWidth: 324
    implicitHeight: column.implicitHeight

    Accessible.role: Accessible.Dialog
    Accessible.name: title.text

    // The keyboard starts on the safe answer.
    onVisibleChanged: if (visible)
        notNow.forceActiveFocus()

    ColumnLayout {
        id: column
        anchors.left: parent.left
        anchors.right: parent.right
        spacing: 12

        Text {
            id: title
            objectName: "consentTitle"
            Layout.fillWidth: true
            text: "Let Falling Fast drive?"
            color: sheet.theme.text
            font.pixelSize: 18
            font.weight: Font.Bold
            wrapMode: Text.WordWrap
            Accessible.role: Accessible.Heading
        }

        Repeater {
            model: [
                {
                    name: "does",
                    text: "Drive moves your pointer and types for you, in the apps on your screen."
                },
                {
                    name: "stop",
                    text: sheet.howToStop
                },
                {
                    name: "asks",
                    text: "Risky steps still ask you first."
                },
                {
                    name: "revoke",
                    text: "You can take this back in Settings."
                }
            ]

            Text {
                required property var modelData
                objectName: "consent-" + modelData.name
                Layout.fillWidth: true
                text: modelData.text
                color: modelData.name === "revoke" ? sheet.theme.textSecondary : sheet.theme.text
                font.pixelSize: 14
                wrapMode: Text.WordWrap
            }
        }

        RowLayout {
            Layout.alignment: Qt.AlignRight
            Layout.topMargin: 4
            spacing: 12

            SheetButton {
                id: notNow
                objectName: "consentDecline"
                KeyNavigation.tab: allow
                KeyNavigation.backtab: allow
                label: "Not now"
                fill: sheet.theme.button
                rim: sheet.theme.buttonRim
                textColor: sheet.theme.text
                onActivated: sheet.declined()
            }

            SheetButton {
                id: allow
                objectName: "consentAccept"
                KeyNavigation.tab: notNow
                KeyNavigation.backtab: notNow
                label: "Allow Drive"
                fill: sheet.theme.approve
                rim: "transparent"
                textColor: sheet.theme.approveText
                onActivated: sheet.accepted()
            }
        }
    }

    component SheetButton: Rectangle {
        id: button
        property string label
        property color fill
        property color rim
        property color textColor
        signal activated

        implicitWidth: caption.implicitWidth + 28
        implicitHeight: 36
        radius: 18
        color: fill
        border.color: activeFocus ? sheet.theme.focus : rim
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
