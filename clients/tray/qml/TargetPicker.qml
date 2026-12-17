// The app a Background or Private task works in. Choosing one is the
// platform's (a window list, or the Wayland window picker): this only shows
// the choice and asks (`choose`).
import QtQuick
import QtQuick.Layouts

Rectangle {
    id: picker

    property Theme theme: Theme {}
    // Empty until an app is chosen.
    property string targetName: ""

    signal choose

    implicitHeight: 44
    radius: 22
    color: theme.field
    border.width: 1
    border.color: theme.fieldRim
    Accessible.role: Accessible.Grouping
    Accessible.name: "Target app"

    RowLayout {
        anchors.fill: parent
        anchors.leftMargin: 16
        anchors.rightMargin: 5
        spacing: 10

        Text {
            text: "App"
            color: picker.theme.textSecondary
            font.pixelSize: 13
            font.weight: Font.Medium
        }

        Text {
            objectName: "targetName"
            Layout.fillWidth: true
            text: picker.targetName !== "" ? picker.targetName : "No app chosen"
            color: picker.targetName !== "" ? picker.theme.text : picker.theme.textSecondary
            font.pixelSize: 15
            font.weight: picker.targetName !== "" ? Font.DemiBold : Font.Normal
            elide: Text.ElideRight
        }

        Rectangle {
            id: chooseButton
            implicitWidth: chooseLabel.implicitWidth + 28
            implicitHeight: 34
            radius: 17
            color: picker.theme.button
            border.width: activeFocus ? 2 : 1
            border.color: activeFocus ? picker.theme.focus : picker.theme.buttonRim
            activeFocusOnTab: true
            Accessible.role: Accessible.Button
            Accessible.name: "Choose an app"
            Accessible.onPressAction: picker.choose()
            Keys.onSpacePressed: picker.choose()
            Keys.onReturnPressed: picker.choose()

            Text {
                id: chooseLabel
                anchors.centerIn: parent
                text: "Choose"
                color: picker.theme.text
                font.pixelSize: 14
                font.weight: Font.DemiBold
            }

            TapHandler {
                onTapped: picker.choose()
            }
        }
    }
}
