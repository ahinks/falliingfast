// A switch with its label (Settings). It only asks: `toggled(on)`; the
// settings' side saves it and the view says what is on.
import QtQuick

Item {
    id: toggle

    property Theme theme: Theme {}
    property string label
    property bool checked: false

    signal toggled(bool on)

    implicitWidth: 44 + 12 + caption.implicitWidth
    implicitHeight: Math.max(26, caption.implicitHeight)
    activeFocusOnTab: true
    Accessible.role: Accessible.CheckBox
    Accessible.name: label
    Accessible.checked: checked
    Accessible.onToggleAction: toggled(!checked)
    Keys.onSpacePressed: toggled(!checked)

    Rectangle {
        id: track
        width: 44
        height: 26
        radius: 13
        anchors.verticalCenter: parent.verticalCenter
        color: toggle.checked ? toggle.theme.approve : toggle.theme.track
        border.width: toggle.activeFocus ? 2 : 1
        border.color: toggle.activeFocus ? toggle.theme.focus : toggle.theme.buttonRim

        Rectangle {
            width: 20
            height: 20
            radius: 10
            y: 3
            x: toggle.checked ? 21 : 3
            color: "#ffffff"
            Behavior on x {
                enabled: toggle.visible && !toggle.theme.reduceMotion
                NumberAnimation {
                    duration: 120
                }
            }
        }
    }

    Text {
        id: caption
        anchors.left: track.right
        anchors.leftMargin: 12
        anchors.right: parent.right
        anchors.verticalCenter: parent.verticalCenter
        text: toggle.label
        color: toggle.theme.text
        font.pixelSize: 14
        wrapMode: Text.WordWrap
    }

    TapHandler {
        onTapped: toggle.toggled(!toggle.checked)
    }
}
