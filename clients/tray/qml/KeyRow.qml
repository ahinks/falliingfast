// One key's row in Settings: whether it is saved, a field to paste a new one
// and Save / Remove. The key is only in the field while it is typed: it
// is cleared the moment it is saved, and the window (and so the field) is
// destroyed when Settings closes.
import QtQuick
import QtQuick.Layouts

ColumnLayout {
    id: row

    property Theme theme: Theme {}
    property string label
    property bool saved: false
    property string hint

    signal keySaved(string key)
    signal keyRemoved

    spacing: 6

    function commit() {
        const key = entry.text.trim();
        if (key === "")
            return;
        entry.text = "";
        row.keySaved(key);
    }

    RowLayout {
        Layout.fillWidth: true
        spacing: 8

        Text {
            Layout.fillWidth: true
            text: row.label
            color: row.theme.text
            font.pixelSize: 14
            font.weight: Font.Medium
            wrapMode: Text.WordWrap
        }

        Text {
            objectName: "keyState"
            text: row.saved ? "Saved" : "Not saved"
            color: row.theme.textSecondary
            font.pixelSize: 13
        }
    }

    RowLayout {
        Layout.fillWidth: true
        spacing: 8

        GlassField {
            id: entry
            objectName: "keyField"
            Layout.fillWidth: true
            theme: row.theme
            secret: true
            bound: false
            placeholder: row.saved ? "Paste a new key to replace it" : "Paste your key"
            accessibleName: row.label
            onAccepted: row.commit()
        }

        GlassButton {
            objectName: "keySave"
            theme: row.theme
            label: "Save"
            primary: true
            onClicked: row.commit()
        }

        GlassButton {
            objectName: "keyRemove"
            theme: row.theme
            label: "Remove"
            visible: row.saved
            onClicked: row.keyRemoved()
        }
    }

    Text {
        Layout.fillWidth: true
        visible: row.hint !== ""
        text: row.hint
        color: row.theme.textSecondary
        font.pixelSize: 12
        wrapMode: Text.WordWrap
    }

    // A key left in the field is not kept when the view changes under it.
    Component.onDestruction: entry.text = ""
}
