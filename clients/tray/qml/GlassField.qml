// A one line text field on the glass (Settings). `secret` hides what is typed.
// `accepted` is Enter; the owner of the field decides what to do with the text
// and clears it.
import QtQuick

Rectangle {
    id: field

    property Theme theme: Theme {}
    property alias text: input.text
    // A plain field shows `value` (what is saved) while it is not being edited
    // and says `committed(text)` when Enter or leaving it ends an edit. A
    // field with `bound: false` (a secret) only holds what is typed.
    property bool bound: true
    property string value
    property string placeholder
    property string accessibleName: placeholder
    property bool secret: false
    property alias inputItem: input

    signal accepted
    signal committed(string text)

    implicitWidth: 200
    implicitHeight: 36
    radius: 18
    color: theme.field
    border.width: input.activeFocus ? 2 : 1
    border.color: input.activeFocus ? theme.focus : theme.fieldRim

    Binding {
        target: input
        property: "text"
        value: field.value
        when: field.bound && !input.activeFocus
        restoreMode: Binding.RestoreNone
    }

    TextInput {
        id: input
        anchors.left: parent.left
        anchors.right: parent.right
        anchors.leftMargin: 14
        anchors.rightMargin: 14
        anchors.verticalCenter: parent.verticalCenter
        color: field.theme.text
        selectionColor: field.theme.accent
        selectedTextColor: "#ffffff"
        font.pixelSize: 14
        clip: true
        echoMode: field.secret ? TextInput.Password : TextInput.Normal
        inputMethodHints: field.secret ? Qt.ImhSensitiveData | Qt.ImhNoPredictiveText : Qt.ImhNone
        Accessible.role: Accessible.EditableText
        Accessible.name: field.accessibleName
        onAccepted: field.accepted()
        onEditingFinished: if (field.bound)
            field.committed(text)
    }

    Text {
        anchors.left: parent.left
        anchors.right: parent.right
        anchors.leftMargin: 14
        anchors.rightMargin: 14
        anchors.verticalCenter: parent.verticalCenter
        visible: input.text === "" && !input.preeditText
        text: field.placeholder
        color: field.theme.placeholder
        font.pixelSize: 14
        elide: Text.ElideRight
    }
}
