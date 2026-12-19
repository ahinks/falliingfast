// The popover's Activity view: the last requests, newest first, and what
// each used as the brain reported it. Rows come from activity.rs (`Row`);
// every word is made there. Clear forgets them; quitting does too.
pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Layouts

ColumnLayout {
    id: activity

    property Theme theme: Theme {}
    // [{title, state, modality, outcome, time, calls, tokens, scope, cost, badges,
    // kinds: [{name, text}]}]
    property var rows: []
    // Rows start open (renders).
    property bool expandAll: false
    // The tallest the list grows before it scrolls.
    property real listHeight: 420

    signal cleared
    signal closed

    spacing: 12

    RowLayout {
        Layout.fillWidth: true
        spacing: 8

        Text {
            objectName: "activityTitle"
            Layout.fillWidth: true
            text: "Activity"
            color: activity.theme.text
            font.pixelSize: 18
            font.weight: Font.Bold
            Accessible.role: Accessible.Heading
        }

        GlassButton {
            objectName: "activityClear"
            theme: activity.theme
            label: "Clear"
            enabled: activity.rows.length > 0
            onClicked: activity.cleared()
        }

        GlassButton {
            objectName: "activityBack"
            theme: activity.theme
            label: "Back"
            primary: true
            onClicked: activity.closed()
        }
    }

    Text {
        objectName: "activityNote"
        Layout.fillWidth: true
        text: "The last 50 requests, until you clear them or quit. Numbers are what the provider reported; cost shows only when it reports one."
        color: activity.theme.textSecondary
        font.pixelSize: 12
        wrapMode: Text.WordWrap
    }

    Text {
        objectName: "activityEmpty"
        Layout.fillWidth: true
        visible: activity.rows.length === 0
        text: "No requests yet."
        color: activity.theme.text
        font.pixelSize: 14
    }

    ListView {
        id: list
        objectName: "activityList"
        Layout.fillWidth: true
        Layout.preferredHeight: Math.min(contentHeight, activity.listHeight)
        visible: activity.rows.length > 0
        clip: true
        spacing: 8
        boundsBehavior: Flickable.StopAtBounds
        model: activity.rows

        delegate: Rectangle {
            id: row
            required property var modelData
            required property int index
            readonly property var details: [modelData.outcome, modelData.time, modelData.calls, modelData.tokens, modelData.cost].filter(t => (t || "") !== "")
            readonly property var kinds: modelData.kinds || []
            // Open: the numbers by kind.
            property bool expanded: activity.expandAll
            objectName: "activityRow-" + index
            width: list.width
            implicitHeight: rowColumn.implicitHeight + 20
            radius: activity.theme.smoked ? 14 : 16
            color: activity.theme.card
            border.width: 1
            border.color: activity.theme.cardRim
            Accessible.role: kinds.length > 0 ? Accessible.Button : Accessible.ListItem
            Accessible.name: [modelData.title, modelData.modality || ""].concat(details).concat(modelData.badges || []).filter(t => t !== "").join(", ")
            Accessible.onPressAction: if (kinds.length > 0)
                expanded = !expanded
            activeFocusOnTab: kinds.length > 0
            Keys.onSpacePressed: if (kinds.length > 0)
                expanded = !expanded

            TapHandler {
                enabled: row.kinds.length > 0
                onTapped: row.expanded = !row.expanded
            }

            ColumnLayout {
                id: rowColumn
                anchors.fill: parent
                anchors.margins: 10
                anchors.leftMargin: 12
                spacing: 4

                RowLayout {
                    Layout.fillWidth: true
                    spacing: 6

                    Text {
                        objectName: "activityRowTitle"
                        Layout.fillWidth: true
                        text: row.modelData.title || ""
                        color: activity.theme.text
                        font.pixelSize: 14
                        font.weight: Font.DemiBold
                        wrapMode: Text.WordWrap
                        maximumLineCount: 2
                        elide: Text.ElideRight
                    }

                    Badge {
                        objectName: "activityModality"
                        visible: (row.modelData.modality || "") !== ""
                        text: row.modelData.modality || ""
                    }

                    Repeater {
                        model: row.modelData.badges || []

                        Badge {
                            required property string modelData
                            objectName: "activityBadge-" + modelData
                            text: modelData
                        }
                    }
                }

                Text {
                    objectName: "activityRowDetails"
                    Layout.fillWidth: true
                    visible: text !== ""
                    text: row.details.join(" \u00b7 ")
                    color: activity.theme.textSecondary
                    font.pixelSize: 12
                    wrapMode: Text.WordWrap
                }

                Text {
                    objectName: "activityRowScope"
                    Layout.fillWidth: true
                    visible: (row.modelData.scope || "") !== ""
                    text: "Counts: " + (row.modelData.scope || "")
                    color: activity.theme.textSecondary
                    font.pixelSize: 12
                    wrapMode: Text.WordWrap
                }

                Text {
                    objectName: "activityRowToggle"
                    visible: row.kinds.length > 0
                    text: row.expanded ? "Hide by kind" : "Show by kind"
                    color: activity.theme.text
                    font.pixelSize: 12
                    font.weight: Font.DemiBold
                    font.underline: true
                }

                Repeater {
                    model: row.expanded ? row.kinds : []

                    Text {
                        required property var modelData
                        objectName: "activityKind"
                        Layout.fillWidth: true
                        text: modelData.name + ": " + modelData.text
                        color: activity.theme.textSecondary
                        font.pixelSize: 12
                        wrapMode: Text.WordWrap
                    }
                }
            }
        }
    }

    component Badge: Rectangle {
        property alias text: label.text
        implicitWidth: label.implicitWidth + 14
        implicitHeight: 20
        radius: 10
        color: activity.theme.chip
        border.width: 1
        border.color: activity.theme.chipRim

        Text {
            id: label
            anchors.centerIn: parent
            color: activity.theme.chipText
            font.pixelSize: 11
            font.weight: Font.DemiBold
        }
    }
}
