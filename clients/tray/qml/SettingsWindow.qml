// The Settings window's content, on the same glass as the popover: models,
// the pointer model, other AIs, voice, look, privacy and Drive. It shows the
// settings view the app sends (settings_edit.rs, never a secret) and asks
// for every change through signals; nothing is decided here. Keys are typed
// into fields that clear at once, and the window is destroyed when it closes.
pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Layouts

Item {
    id: settings

    property Theme theme: Theme {}
    // The view, as settings_edit.rs sends it.
    property var view: ({})
    // False lays everything out at its full height (the contrast renders).
    property bool scrolling: true

    // One edit: the field and its value as settings_edit.rs reads them.
    signal changed(string field, string value)
    signal keySaved(string kind, string key)
    signal keyRemoved(string kind)
    signal copyRequested(string kind)
    signal testRequested
    signal newTokenRequested
    // Local engines: kind is "dexter" or "small".
    signal engineInstallRequested(string kind)
    signal engineCancelRequested(string kind)
    signal engineRemoveRequested(string kind)
    signal linkRequested(string url)
    signal closeRequested
    // The title was dragged: the window manager moves the window.
    signal moveRequested

    readonly property var local: view.local || ({})
    readonly property var pointer: view.pointer || ({})
    readonly property var servers: pointer.servers || []
    readonly property var vendorNames: ({
            "ollama": "Ollama",
            "lmstudio": "LM Studio",
            "vllm": "vLLM",
            "openai-compatible": "OpenAI-compatible"
        })

    implicitWidth: 560
    implicitHeight: scrolling ? 700 : column.implicitHeight + 48

    Accessible.role: Accessible.Pane
    Accessible.name: "Settings"

    Glass {
        anchors.fill: parent
        theme: settings.theme
    }

    Keys.onEscapePressed: settings.closeRequested()

    Flickable {
        id: scroll
        anchors.fill: parent
        anchors.margins: 1
        contentWidth: width
        contentHeight: column.implicitHeight + 48
        interactive: settings.scrolling
        clip: true
        boundsBehavior: Flickable.StopAtBounds

        ColumnLayout {
            id: column
            x: 24
            y: 24
            width: scroll.width - 48
            spacing: 14

            RowLayout {
                Layout.fillWidth: true

                Text {
                    objectName: "settingsTitle"
                    Layout.fillWidth: true
                    text: "Settings"
                    color: settings.theme.text
                    font.pixelSize: 22
                    font.weight: Font.Bold
                    Accessible.role: Accessible.Heading

                    DragHandler {
                        target: null
                        onActiveChanged: if (active)
                            settings.moveRequested()
                    }
                }

                GlassButton {
                    objectName: "closeSettings"
                    theme: settings.theme
                    label: "Done"
                    primary: true
                    onClicked: settings.closeRequested()
                }
            }

            Text {
                objectName: "settingsMessage"
                Layout.fillWidth: true
                visible: text !== ""
                text: [settings.view.banner || "", settings.view.message || "", settings.view.keyring_error || ""].filter(t => t !== "").join(" ")
                color: settings.theme.alert
                font.pixelSize: 13
                wrapMode: Text.WordWrap
            }

            // ---------------------------------------------------------- Models
            Heading {
                text: "Models"
            }

            GlassChoice {
                objectName: "providerChoice"
                Layout.fillWidth: true
                theme: settings.theme
                options: (settings.view.providers || []).map(p => ({
                            value: p.name,
                            label: p.name
                        }))
                current: settings.view.provider || ""
                onPicked: value => settings.changed("provider", value)
            }

            Note {
                text: settings.view.key_hint || ""
            }

            GlassField {
                objectName: "modelField"
                Layout.fillWidth: true
                theme: settings.theme
                placeholder: "Model: " + (settings.view.default_model || "")
                accessibleName: "Model"
                value: settings.view.model || ""
                onCommitted: text => settings.changed("model", text)
            }

            KeyRow {
                objectName: "providerKey"
                Layout.fillWidth: true
                visible: settings.view.needs_key || false
                theme: settings.theme
                label: (settings.view.provider || "") + " key"
                saved: settings.view.key_saved || false
                onKeySaved: key => settings.keySaved("provider", key)
                onKeyRemoved: settings.keyRemoved("provider")
            }

            ColumnLayout {
                objectName: "localServer"
                Layout.fillWidth: true
                visible: settings.view.provider === "Local"
                spacing: 8

                Text {
                    text: "Where the model runs"
                    color: settings.theme.text
                    font.pixelSize: 14
                    font.weight: Font.Medium
                }

                GlassChoice {
                    objectName: "vendorChoice"
                    Layout.fillWidth: true
                    theme: settings.theme
                    options: (settings.local.vendors || []).map(v => ({
                                value: v,
                                label: settings.vendorNames[v] || v
                            }))
                    current: settings.local.vendor || ""
                    onPicked: value => settings.changed("local.vendor", value)
                }

                GlassField {
                    objectName: "localAddress"
                    Layout.fillWidth: true
                    theme: settings.theme
                    placeholder: "Address (empty uses the usual one)"
                    accessibleName: "Server address"
                    value: settings.local.address || ""
                    onCommitted: text => settings.changed("local.address", text)
                }

                Text {
                    objectName: "localWarning"
                    Layout.fillWidth: true
                    visible: (settings.local.warning || "") !== ""
                    text: settings.local.warning || ""
                    color: settings.theme.alert
                    font.pixelSize: 13
                    wrapMode: Text.WordWrap
                }

                GlassToggle {
                    objectName: "localCleartext"
                    Layout.fillWidth: true
                    visible: settings.local.cleartext || false
                    theme: settings.theme
                    label: "Allow unencrypted on my network"
                    checked: settings.local.allow_cleartext || false
                    onToggled: on => settings.changed("local.allow_cleartext", on ? "true" : "false")
                }
            }

            KeyRow {
                objectName: "openaiKey"
                Layout.fillWidth: true
                visible: settings.view.openai_key_extra || false
                theme: settings.theme
                label: "OpenAI key for voice and safety checks"
                hint: "Optional. Speaking to Falling Fast and checking risky steps use it."
                saved: settings.view.openai_key_saved || false
                onKeySaved: key => settings.keySaved("openai", key)
                onKeyRemoved: settings.keyRemoved("openai")
            }

            // ---------------------------------------------------------- Pointer model
            Heading {
                text: "Pointer model"
            }

            GlassChoice {
                objectName: "pointerChoice"
                Layout.fillWidth: true
                theme: settings.theme
                options: [
                    {
                        value: "auto",
                        label: "Auto"
                    },
                    {
                        value: "off",
                        label: "Off"
                    }
                ].concat(settings.servers.map((d, i) => ({
                            value: "server:" + i,
                            label: d.name
                        })))
                current: settings.pointer.mode === "fixed" ? "server:" + settings.pointer.fixed : (settings.pointer.mode || "auto")
                onPicked: value => settings.changed("pointer", value)
            }

            Text {
                objectName: "pointerStatus"
                Layout.fillWidth: true
                text: settings.pointer.status || ""
                color: settings.theme.text
                font.pixelSize: 14
                font.weight: Font.Medium
                wrapMode: Text.WordWrap
            }

            Repeater {
                model: settings.pointer.results || []

                Text {
                    required property var modelData
                    objectName: "pointerResult"
                    Layout.fillWidth: true
                    text: modelData.name + ": " + modelData.text
                    color: settings.theme.textSecondary
                    font.pixelSize: 13
                    wrapMode: Text.WordWrap
                }
            }

            RowLayout {
                spacing: 8

                GlassButton {
                    objectName: "testPointer"
                    theme: settings.theme
                    label: "Test now"
                    enabled: !(settings.pointer.testing || false)
                    onClicked: settings.testRequested()
                }
            }

            Note {
                objectName: "pointerNote"
                text: settings.pointer.note || ""
            }

            Repeater {
                // One block per server; blocks stay while their fields change.
                model: settings.servers.length

                ColumnLayout {
                    id: serverBlock
                    required property int index
                    readonly property var server: settings.servers[index] || ({})
                    objectName: "server" + index
                    Layout.fillWidth: true
                    spacing: 6

                    RowLayout {
                        Layout.fillWidth: true
                        spacing: 8

                        GlassField {
                            objectName: "serverName"
                            Layout.preferredWidth: 150
                            theme: settings.theme
                            placeholder: "Name"
                            accessibleName: "Server name"
                            value: serverBlock.server.name || ""
                            onCommitted: text => settings.changed("server." + serverBlock.index + ".name", text)
                        }

                        GlassField {
                            objectName: "serverUrl"
                            Layout.fillWidth: true
                            theme: settings.theme
                            placeholder: "ws://host:8770/ws"
                            accessibleName: "Server address"
                            value: serverBlock.server.url || ""
                            onCommitted: text => settings.changed("server." + serverBlock.index + ".url", text)
                        }

                        GlassButton {
                            objectName: "serverRemove"
                            theme: settings.theme
                            label: "Remove"
                            onClicked: settings.changed("server.remove", String(serverBlock.index))
                        }
                    }

                    Text {
                        Layout.fillWidth: true
                        visible: (serverBlock.server.warning || "") !== ""
                        text: serverBlock.server.warning || ""
                        color: settings.theme.alert
                        font.pixelSize: 13
                        wrapMode: Text.WordWrap
                    }

                    GlassToggle {
                        objectName: "serverCleartext"
                        Layout.fillWidth: true
                        visible: serverBlock.server.cleartext || false
                        theme: settings.theme
                        label: "Allow unencrypted on my network"
                        checked: serverBlock.server.allow_cleartext || false
                        onToggled: on => settings.changed("server." + serverBlock.index + ".allow_cleartext", on ? "true" : "false")
                    }

                    KeyRow {
                        objectName: "serverKey"
                        Layout.fillWidth: true
                        theme: settings.theme
                        label: "Key for " + (serverBlock.server.name || "")
                        saved: serverBlock.server.key_saved || false
                        onKeySaved: key => settings.keySaved("dexter:" + serverBlock.index, key)
                        onKeyRemoved: settings.keyRemoved("dexter:" + serverBlock.index)
                    }
                }
            }

            RowLayout {
                Layout.fillWidth: true
                spacing: 8

                GlassField {
                    id: newName
                    objectName: "newServerName"
                    Layout.preferredWidth: 150
                    theme: settings.theme
                    bound: false
                    placeholder: "New server name"
                    accessibleName: "New server name"
                }

                GlassField {
                    id: newUrl
                    objectName: "newServerUrl"
                    Layout.fillWidth: true
                    theme: settings.theme
                    bound: false
                    placeholder: "ws://host:8770/ws"
                    accessibleName: "New server address"
                }

                GlassButton {
                    objectName: "addServer"
                    theme: settings.theme
                    label: "Add"
                    onClicked: {
                        settings.changed("server.add", newName.text + "\t" + newUrl.text);
                        newName.text = "";
                        newUrl.text = "";
                    }
                }
            }

            // ---------------------------------------------------------- Local engines
            Heading {
                text: "Local engines"
            }

            LocalEngines {
                objectName: "localEngines"
                Layout.fillWidth: true
                theme: settings.theme
                view: settings.view.engines || ({})
                onInstallRequested: kind => settings.engineInstallRequested(kind)
                onCancelRequested: kind => settings.engineCancelRequested(kind)
                onRemoveRequested: kind => settings.engineRemoveRequested(kind)
                onLinkOpened: url => settings.linkRequested(url)
            }

            // ---------------------------------------------------------- Other AIs
            Heading {
                text: "Other AIs"
            }

            OtherAis {
                objectName: "otherAis"
                Layout.fillWidth: true
                theme: settings.theme
                mcp: settings.view.mcp || ({})
                onCopyRequested: kind => settings.copyRequested(kind)
                onChanged: (field, value) => settings.changed(field, value)
                onNewTokenRequested: settings.newTokenRequested()
            }

            // ---------------------------------------------------------- Voice
            Heading {
                text: "Voice"
            }

            GlassToggle {
                objectName: "speakReplies"
                Layout.fillWidth: true
                theme: settings.theme
                label: "Speak replies aloud"
                checked: settings.view.speak_replies || false
                onToggled: on => settings.changed("speak_replies", on ? "true" : "false")
            }

            Note {
                text: "Push to talk: hold " + (settings.view.ptt_key || "Ctrl+Space") + " and speak. A tap opens the popover."
            }

            // ---------------------------------------------------------- Look
            Heading {
                text: "Look"
            }

            GlassChoice {
                objectName: "lookChoice"
                Layout.fillWidth: true
                theme: settings.theme
                options: [
                    {
                        value: "FollowSystem",
                        label: "Follow system"
                    },
                    {
                        value: "LiquidGlass",
                        label: "Liquid Glass"
                    },
                    {
                        value: "SmokedGlass",
                        label: "Smoked glass"
                    }
                ]
                current: settings.view.look || "FollowSystem"
                onPicked: value => settings.changed("look", value)
            }

            GlassToggle {
                objectName: "startAtLogin"
                Layout.fillWidth: true
                theme: settings.theme
                label: "Start Falling Fast when I sign in"
                checked: settings.view.start_at_login || false
                onToggled: on => settings.changed("start_at_login", on ? "true" : "false")
            }

            // ---------------------------------------------------------- Safety
            Heading {
                text: "Safety"
            }

            GlassToggle {
                objectName: "confirmations"
                Layout.fillWidth: true
                theme: settings.theme
                label: "Ask before risky steps"
                checked: settings.view.confirmations ?? true
                onToggled: on => settings.changed("confirmations", on ? "true" : "false")
            }

            Note {
                objectName: "confirmationsWarning"
                visible: !(settings.view.confirmations ?? true)
                font.weight: Font.DemiBold
                text: "Falling Fast now sends, deletes, pays and enters passwords without asking you. You may not be able to undo a mistake. Quitting an app, closing a window and requests from other AIs still ask."
            }

            RowLayout {
                objectName: "confirmSecondsRow"
                visible: settings.view.confirmations ?? true
                Layout.fillWidth: true
                spacing: 8

                Text {
                    Layout.fillWidth: true
                    text: "The question waits this many seconds, then answers No."
                    color: settings.theme.text
                    font.pixelSize: 14
                    wrapMode: Text.WordWrap
                }

                GlassField {
                    objectName: "confirmSeconds"
                    Layout.preferredWidth: 70
                    theme: settings.theme
                    accessibleName: "Seconds before a question answers No"
                    value: String(settings.view.confirm_countdown_s || 10)
                    onCommitted: text => settings.changed("confirm_countdown_s", text)
                }
            }

            GlassToggle {
                objectName: "hardBlocks"
                Layout.fillWidth: true
                theme: settings.theme
                label: "Block dangerous commands"
                checked: settings.view.hard_blocks ?? true
                onToggled: on => settings.changed("hard_blocks", on ? "true" : "false")
            }

            Note {
                objectName: "hardBlocksNote"
                readonly property bool asks: settings.view.confirmations ?? true
                readonly property bool blocks: settings.view.hard_blocks ?? true
                font.weight: blocks ? Font.Normal : Font.DemiBold
                text: blocks ? "Refuses terminal commands that can wipe or break this computer, even if you ask for them." : asks ? "Commands that can wipe or break this computer now ask first instead of being refused. Other AIs are still blocked." : "Nothing stops a command that can wipe or break this computer, and nothing asks. Text on a web page could trick the model into typing one. Other AIs are still blocked."
            }

            Note {
                objectName: "stopNote"
                text: "The stop keys always work: Super+Esc, or Win+Esc on Windows."
            }

            GlassToggle {
                objectName: "offlineCheck"
                Layout.fillWidth: true
                theme: settings.theme
                label: "Check for risk on this computer only"
                checked: settings.view.offline_check || false
                onToggled: on => settings.changed("offline_check", on ? "true" : "false")
            }

            Note {
                objectName: "offlineCheckNote"
                text: settings.view.offline_check ? "The safety check uses no tokens and sends no screenshot. It goes by words and cannot see the screen, so it can miss more." : "With an OpenAI key saved, OpenAI gets a screenshot to check each click, press and typed line. Turn this on to save those tokens."
            }

            // ---------------------------------------------------------- Privacy and Drive
            Heading {
                text: "Privacy and Drive"
            }

            Note {
                text: "Keys and the token for other apps live in your system's secret store. They are never written to Falling Fast's files or logs."
            }

            Text {
                objectName: "driveState"
                Layout.fillWidth: true
                text: settings.view.drive_consent ? "Drive is allowed. It moves your pointer and types for you." : "Drive is off until you allow it from the popover."
                color: settings.theme.text
                font.pixelSize: 14
                wrapMode: Text.WordWrap
            }

            GlassButton {
                objectName: "revokeDrive"
                visible: settings.view.drive_consent || false
                theme: settings.theme
                label: "Take back Drive consent"
                onClicked: settings.changed("drive_consent", "false")
            }
        }
    }

    component Heading: Text {
        Layout.fillWidth: true
        Layout.topMargin: 10
        color: settings.theme.text
        font.pixelSize: 17
        font.weight: Font.Bold
        Accessible.role: Accessible.Heading
    }

    component Note: Text {
        Layout.fillWidth: true
        visible: text !== ""
        color: settings.theme.textSecondary
        font.pixelSize: 12
        wrapMode: Text.WordWrap
    }
}
