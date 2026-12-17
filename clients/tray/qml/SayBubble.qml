// What an assistant says, in a small glass bubble beside its drop. It shows
// when the text changes and goes after a time that grows with its length
// (3 to 9 s); the timer runs only while it shows.
import QtQuick

Glass {
    id: bubble

    property string text: ""
    // Changes each time something is said, even the same words again.
    property int serial: 0
    readonly property int holdMs: Math.max(3000, Math.min(9000, text.length * 70))
    property bool showing: false

    function refresh() {
        showing = text !== "";
        if (showing)
            hold.restart();
        else
            hold.stop();
    }

    onTextChanged: refresh()
    onSerialChanged: refresh()
    Component.onCompleted: if (text !== "") {
        showing = true;
        hold.restart();
    }

    objectName: "bubble"
    compact: true
    radius: 16
    visible: showing
    width: Math.min(280, words.implicitWidth + 28)
    height: words.implicitHeight + 20
    Accessible.role: Accessible.StaticText
    Accessible.name: text

    Timer {
        id: hold
        interval: bubble.holdMs
        onTriggered: bubble.showing = false
    }

    Text {
        id: words
        objectName: "bubbleText"
        x: 14
        y: 10
        width: Math.min(implicitWidth, 280 - 28)
        text: bubble.text
        color: bubble.theme.text
        font.pixelSize: 14
        wrapMode: Text.WordWrap
        maximumLineCount: 4
        elide: Text.ElideRight
    }
}
