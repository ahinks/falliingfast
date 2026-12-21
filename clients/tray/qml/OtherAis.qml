// Settings, "Other AIs": setup text for Claude Code, Codex and Cursor to
// copy, and the optional HTTP server for other apps. The token is never
// here: "Copy header" asks the app to put it on the clipboard, and the
// view only says whether one is saved.
import QtQuick
import QtQuick.Layouts

ColumnLayout {
    id: other

    property Theme theme: Theme {}
    // {on, starting, running, url, error, token_saved} from the settings view.
    property var mcp: ({})

    signal copyRequested(string kind)
    signal changed(string field, string value)
    signal newTokenRequested

    spacing: 10

    Text {
        Layout.fillWidth: true
        text: "Other AIs can watch your screen and start tasks through Falling Fast, behind the same safety checks. With Falling Fast open they use its first assistant, and show up here like any task."
        color: other.theme.textSecondary
        font.pixelSize: 13
        wrapMode: Text.WordWrap
    }

    Flow {
        Layout.fillWidth: true
        spacing: 8

        GlassButton {
            objectName: "copyClaudeCode"
            theme: other.theme
            label: "Copy for Claude Code"
            onClicked: other.copyRequested("claude-code")
        }
        GlassButton {
            objectName: "copyCodex"
            theme: other.theme
            label: "Copy for Codex"
            onClicked: other.copyRequested("codex")
        }
        GlassButton {
            objectName: "copyCursor"
            theme: other.theme
            label: "Copy for Cursor"
            onClicked: other.copyRequested("cursor")
        }
    }

    GlassToggle {
        objectName: "mcpSwitch"
        Layout.fillWidth: true
        theme: other.theme
        label: "HTTP server for other apps"
        checked: other.mcp.on || false
        onToggled: on => other.changed("mcp_http", on ? "true" : "false")
    }

    Text {
        objectName: "mcpError"
        Layout.fillWidth: true
        visible: (other.mcp.error || "") !== ""
        text: other.mcp.error || ""
        color: other.theme.alert
        font.pixelSize: 13
        wrapMode: Text.WordWrap
    }

    Text {
        objectName: "mcpStarting"
        Layout.fillWidth: true
        visible: other.mcp.starting || false
        text: "Starting the server."
        color: other.theme.textSecondary
        font.pixelSize: 13
    }

    ColumnLayout {
        objectName: "mcpDetails"
        Layout.fillWidth: true
        visible: other.mcp.running || false
        spacing: 8

        Text {
            objectName: "mcpUrl"
            Layout.fillWidth: true
            text: other.mcp.url || ""
            color: other.theme.text
            font.pixelSize: 13
            font.family: "monospace"
            wrapMode: Text.WrapAnywhere
        }

        Text {
            Layout.fillWidth: true
            text: "Only this computer can reach it, and every request needs the token as an Authorization: Bearer header."
            color: other.theme.textSecondary
            font.pixelSize: 12
            wrapMode: Text.WordWrap
        }

        Flow {
            Layout.fillWidth: true
            spacing: 8

            GlassButton {
                objectName: "copyUrl"
                theme: other.theme
                label: "Copy URL"
                onClicked: other.copyRequested("mcp-url")
            }
            GlassButton {
                objectName: "copyHeader"
                theme: other.theme
                label: "Copy header"
                onClicked: other.copyRequested("mcp-header")
            }
            GlassButton {
                objectName: "newToken"
                theme: other.theme
                label: "New token"
                onClicked: other.newTokenRequested()
            }
        }
    }
}
