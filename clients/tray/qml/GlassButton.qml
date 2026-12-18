// A pill button on the glass (Settings). `primary` is the accent one.
import QtQuick

Rectangle {
    id: button

    property Theme theme: Theme {}
    property string label
    property bool primary: false

    signal clicked

    implicitWidth: caption.implicitWidth + 28
    implicitHeight: 34
    radius: 17
    opacity: enabled ? 1 : 0.5
    color: primary ? (tap.pressed ? Qt.darker(theme.approve, 1.15) : theme.approve) : (tap.pressed ? Qt.darker(theme.button, 1.08) : theme.button)
    border.width: activeFocus ? 2 : 1
    border.color: activeFocus ? theme.focus : (primary ? "transparent" : theme.buttonRim)
    activeFocusOnTab: true
    Accessible.role: Accessible.Button
    Accessible.name: label
    Accessible.onPressAction: clicked()
    Keys.onReturnPressed: clicked()
    Keys.onSpacePressed: clicked()

    Text {
        id: caption
        anchors.centerIn: parent
        text: button.label
        color: button.primary ? button.theme.approveText : button.theme.text
        font.pixelSize: 13
        font.weight: Font.DemiBold
    }

    TapHandler {
        id: tap
        onTapped: button.clicked()
    }
}
