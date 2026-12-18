// One choice from a few (Settings): chips that wrap. `options` is
// [{value, label}]; it only asks (`picked(value)`).
pragma ComponentBehavior: Bound
import QtQuick

Flow {
    id: choice

    property Theme theme: Theme {}
    property var options: []
    property string current

    signal picked(string value)

    spacing: 8

    Repeater {
        model: choice.options

        Rectangle {
            id: chip
            required property var modelData
            readonly property bool selected: modelData.value === choice.current

            implicitWidth: caption.implicitWidth + 24
            implicitHeight: 32
            radius: 16
            color: selected ? choice.theme.segment : choice.theme.track
            border.width: activeFocus ? 2 : 1
            border.color: activeFocus ? choice.theme.focus : choice.theme.buttonRim
            activeFocusOnTab: true
            Accessible.role: Accessible.RadioButton
            Accessible.name: modelData.label
            Accessible.checked: selected
            Accessible.onPressAction: choice.picked(modelData.value)
            Keys.onSpacePressed: choice.picked(modelData.value)
            Keys.onReturnPressed: choice.picked(modelData.value)

            Text {
                id: caption
                anchors.centerIn: parent
                text: chip.modelData.label
                color: chip.selected ? choice.theme.segmentText : choice.theme.segmentIdleText
                font.pixelSize: 13
                font.weight: chip.selected ? Font.DemiBold : Font.Normal
            }

            TapHandler {
                onTapped: choice.picked(chip.modelData.value)
            }
        }
    }
}
