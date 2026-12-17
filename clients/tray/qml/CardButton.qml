// A small round button on a card (Stop, ×).
import QtQuick

Rectangle {
    id: button

    property Theme theme: Theme {}
    property string label
    property string accessibleName: label
    // A coloured mark before the label (Stop's square); none when transparent.
    property color dot: "transparent"

    signal clicked

    implicitWidth: dot.a > 0 ? text.implicitWidth + 40 : 34
    implicitHeight: 34
    radius: 17
    color: tap.pressed ? Qt.darker(theme.button, 1.08) : theme.button
    border.width: activeFocus ? 2 : 1
    border.color: activeFocus ? theme.focus : theme.buttonRim
    activeFocusOnTab: true
    Accessible.role: Accessible.Button
    Accessible.name: accessibleName
    Accessible.onPressAction: clicked()
    Keys.onSpacePressed: clicked()
    Keys.onReturnPressed: clicked()

    Row {
        anchors.centerIn: parent
        spacing: 7

        Rectangle {
            visible: button.dot.a > 0
            anchors.verticalCenter: parent.verticalCenter
            width: 10
            height: 10
            radius: 3
            color: button.dot
        }

        Text {
            id: text
            text: button.label
            color: button.theme.text
            font.pixelSize: button.dot.a > 0 ? 14 : 18
            font.weight: Font.DemiBold
        }
    }

    TapHandler {
        id: tap
        onTapped: button.clicked()
    }
}
