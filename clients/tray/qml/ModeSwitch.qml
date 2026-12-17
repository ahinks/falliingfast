// The mode switch: Dry run, Guide, Background, Drive. It only asks
// (`picked`); the assistants' side decides and sets `mode`. Drive stays
// locked unless the person consented and Drive is unlocked on this platform;
// picking it then asks for consent instead (`lockedPicked`).
pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Layouts

Rectangle {
    id: modes

    property Theme theme: Theme {}
    // "dry-run", "guide", "background" or "drive".
    property string mode: "dry-run"
    property bool driveConsent: false
    // Drive's real-desktop checks passed on this platform (platform_flags.rs).
    property bool drivePlatform: false
    readonly property bool driveLocked: !(driveConsent && drivePlatform)

    signal picked(string mode)
    signal lockedPicked

    implicitHeight: 46
    radius: 18
    color: theme.track
    Accessible.role: Accessible.PageTabList
    Accessible.name: "Mode"

    RowLayout {
        anchors.fill: parent
        anchors.margins: 4
        spacing: 4

        Repeater {
            model: [
                {
                    name: "dry-run",
                    label: "Dry run"
                },
                {
                    name: "guide",
                    label: "Guide"
                },
                {
                    name: "background",
                    label: "Background"
                },
                {
                    name: "drive",
                    label: "Drive"
                }
            ]

            delegate: Rectangle {
                id: segment

                required property var modelData
                readonly property string name: modelData.name
                readonly property string label: modelData.label
                readonly property bool locked: name === "drive" && modes.driveLocked
                readonly property bool active: modes.mode === name

                function choose() {
                    if (locked)
                        modes.lockedPicked();
                    else if (!active)
                        modes.picked(name);
                }

                objectName: "mode-" + name
                Layout.fillWidth: true
                Layout.fillHeight: true
                Layout.preferredWidth: row.implicitWidth + 16
                radius: 14
                color: active ? modes.theme.segment : "transparent"
                border.width: activeFocus ? 2 : 0
                border.color: modes.theme.focus
                activeFocusOnTab: true

                Accessible.role: Accessible.PageTab
                Accessible.name: label
                Accessible.checked: active
                Accessible.description: !locked ? "" : (modes.driveConsent ? "Drive is not available on this desktop yet." : "Drive needs your consent first.")
                Accessible.onPressAction: choose()
                Keys.onSpacePressed: choose()
                Keys.onReturnPressed: choose()

                // A soft lift under the chosen segment.
                Rectangle {
                    z: -1
                    visible: segment.active
                    anchors.fill: parent
                    anchors.topMargin: 3
                    anchors.bottomMargin: -3
                    radius: segment.radius
                    color: modes.theme.segmentShadow
                    opacity: 0.6
                }

                RowLayout {
                    id: row
                    anchors.centerIn: parent
                    spacing: 5

                    Text {
                        text: segment.label
                        color: segment.active ? modes.theme.segmentText : modes.theme.segmentIdleText
                        font.pixelSize: 14
                        font.weight: Font.DemiBold
                    }

                    // A small padlock.
                    Item {
                        visible: segment.locked
                        implicitWidth: 9
                        implicitHeight: 12
                        Rectangle {
                            x: 1.5
                            width: 6
                            height: 7
                            radius: 3
                            color: "transparent"
                            border.width: 1.5
                            border.color: modes.theme.segmentIdleText
                        }
                        Rectangle {
                            y: 5
                            width: 9
                            height: 7
                            radius: 1.5
                            color: modes.theme.segmentIdleText
                        }
                    }
                }

                TapHandler {
                    onTapped: segment.choose()
                }
            }
        }
    }
}
