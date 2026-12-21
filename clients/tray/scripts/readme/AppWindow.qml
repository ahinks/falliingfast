// A made-up file manager window for the README pictures: something for the
// assistants to work on. Not part of the app.
pragma ComponentBehavior: Bound
import QtQuick

Rectangle {
    id: app

    property bool dark: false
    property int selected: -1
    readonly property color ink: dark ? "#ececf1" : "#17181d"
    readonly property color soft: dark ? "#8f919e" : "#6b6d79"
    readonly property var files: [["Invoice March.pdf", "PDF document", "184 KB", "#e0446a"], ["Invoice April.pdf", "PDF document", "191 KB", "#e0446a"], ["Budget 2027.ods", "Spreadsheet", "42 KB", "#1f9d62"], ["Team photo.jpg", "Image", "3.1 MB", "#3b82f6"], ["Meeting notes.md", "Text", "6 KB", "#8a8c98"], ["photos-backup.zip", "Archive", "812 MB", "#e8962a"], ["old-drivers.zip", "Archive", "96 MB", "#e8962a"], ["Roadmap.odp", "Slides", "2.4 MB", "#7c3aed"], ["Contract draft.odt", "Document", "38 KB", "#3b82f6"]]

    radius: 12
    color: dark ? "#1d1e25" : "#ffffff"
    border.width: 1
    border.color: dark ? Qt.rgba(1, 1, 1, 0.10) : Qt.rgba(0, 0, 0, 0.10)

    Rectangle {
        id: side
        width: 170
        height: parent.height
        radius: 12
        color: app.dark ? "#17181e" : "#f3f3f7"

        Column {
            x: 14
            y: 56
            spacing: 6

            Repeater {
                model: ["Home", "Desktop", "Documents", "Downloads", "Pictures", "Trash"]

                Rectangle {
                    required property string modelData
                    readonly property bool on: modelData === "Downloads"
                    width: 142
                    height: 30
                    radius: 8
                    color: on ? (app.dark ? Qt.rgba(1, 1, 1, 0.09) : Qt.rgba(0, 0, 0, 0.07)) : "transparent"

                    Rectangle {
                        x: 9
                        width: 12
                        height: 12
                        radius: 3.5
                        anchors.verticalCenter: parent.verticalCenter
                        color: parent.on ? (app.dark ? "#a78bfa" : "#7c3aed") : (app.dark ? "#4a4c58" : "#cfd0d8")
                    }
                    Text {
                        x: 30
                        anchors.verticalCenter: parent.verticalCenter
                        text: parent.modelData
                        color: app.ink
                        font.pixelSize: 13
                        font.weight: parent.on ? Font.DemiBold : Font.Normal
                    }
                }
            }
        }
    }

    Text {
        x: 192
        y: 18
        text: "Downloads"
        color: app.ink
        font.pixelSize: 15
        font.weight: Font.Bold
    }
    Text {
        x: 280
        y: 20
        text: app.files.length + " items"
        color: app.soft
        font.pixelSize: 12
    }
    Row {
        anchors.right: parent.right
        anchors.rightMargin: 18
        y: 22
        spacing: 14

        Repeater {
            model: 3

            Rectangle {
                width: 11
                height: 11
                radius: 5.5
                color: app.dark ? "#4a4c58" : "#cfd0d8"
            }
        }
    }
    Rectangle {
        x: 170
        y: 54
        width: parent.width - 170
        height: 1
        color: app.dark ? Qt.rgba(1, 1, 1, 0.08) : Qt.rgba(0, 0, 0, 0.08)
    }

    Column {
        x: 180
        y: 64
        width: parent.width - 190

        Repeater {
            model: app.files

            Rectangle {
                id: row
                required property var modelData
                required property int index
                width: parent.width
                height: 40
                radius: 8
                visible: 64 + (index + 1) * 40 < app.height
                color: index === app.selected ? (app.dark ? Qt.rgba(139 / 255, 92 / 255, 246 / 255, 0.28) : Qt.rgba(124 / 255, 58 / 255, 237 / 255, 0.13)) : (index % 2 ? (app.dark ? Qt.rgba(1, 1, 1, 0.03) : "#f6f6f9") : "transparent")

                Rectangle {
                    x: 12
                    width: 18
                    height: 22
                    radius: 4
                    anchors.verticalCenter: parent.verticalCenter
                    color: row.modelData[3]
                    opacity: 0.85
                }
                Text {
                    x: 42
                    anchors.verticalCenter: parent.verticalCenter
                    text: row.modelData[0]
                    color: app.ink
                    font.pixelSize: 14
                    font.weight: Font.DemiBold
                }
                Text {
                    x: parent.width * 0.52
                    anchors.verticalCenter: parent.verticalCenter
                    text: row.modelData[1]
                    color: app.soft
                    font.pixelSize: 13
                }
                Text {
                    anchors.right: parent.right
                    anchors.rightMargin: 16
                    anchors.verticalCenter: parent.verticalCenter
                    text: row.modelData[2]
                    color: app.soft
                    font.pixelSize: 13
                }
            }
        }
    }
}
