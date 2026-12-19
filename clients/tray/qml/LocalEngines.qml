// Settings, "Local engines": Dexter-1 installed on this PC, and the small
// pointer model through Ollama. Each says its size before anything
// downloads, shows its progress with Cancel, and asks the app for every
// action; the words come from engines.rs.
pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Layouts

ColumnLayout {
    id: engines

    property Theme theme: Theme {}
    // {dexter: {installed, size, job: {running, step, fraction}, status,
    // too_slow, message, can_install}, small: {model, size, ollama, link,
    // missing, job, in_use, message}} from the settings view.
    property var view: ({})

    // kind: "dexter" or "small".
    signal installRequested(string kind)
    signal cancelRequested(string kind)
    signal removeRequested(string kind)
    signal linkOpened(string url)

    readonly property var dexter: view.dexter || ({})
    readonly property var small: view.small || ({})

    spacing: 10

    Text {
        Layout.fillWidth: true
        text: "Run a pointer model on this PC. Nothing downloads until you click."
        color: engines.theme.textSecondary
        font.pixelSize: 13
        wrapMode: Text.WordWrap
    }

    // ---------------------------------------------------------- Dexter-1
    Text {
        text: "Dexter-1"
        color: engines.theme.text
        font.pixelSize: 15
        font.weight: Font.DemiBold
    }

    Line {
        objectName: "dexterSize"
        visible: !(engines.dexter.installed || false) && !engines.jobOf(engines.dexter).running
        text: engines.dexter.size || ""
    }

    Line {
        objectName: "dexterStatus"
        text: engines.dexter.status || ""
        color: (engines.dexter.too_slow || false) ? engines.theme.alert : engines.theme.text
    }

    Line {
        objectName: "dexterMessage"
        text: engines.dexter.message || ""
        color: engines.theme.alert
    }

    Job {
        objectName: "dexterJob"
        job: engines.jobOf(engines.dexter)
        onCancelled: engines.cancelRequested("dexter")
    }

    RowLayout {
        spacing: 8
        visible: !engines.jobOf(engines.dexter).running

        GlassButton {
            objectName: "dexterInstall"
            visible: !(engines.dexter.installed || false)
            enabled: engines.dexter.can_install || false
            theme: engines.theme
            label: "Download and install"
            primary: true
            onClicked: engines.installRequested("dexter")
        }

        GlassButton {
            objectName: "dexterRemove"
            visible: engines.dexter.installed || false
            theme: engines.theme
            label: "Remove Dexter-1"
            primary: engines.dexter.too_slow || false
            onClicked: engines.removeRequested("dexter")
        }
    }

    // ---------------------------------------------------------- the small pointer model
    Text {
        Layout.topMargin: 6
        text: "Small pointer model"
        color: engines.theme.text
        font.pixelSize: 15
        font.weight: Font.DemiBold
    }

    Line {
        text: (engines.small.model || "") + " finds the spot for one click at a time. It needs Ollama."
        color: engines.theme.textSecondary
    }

    Line {
        objectName: "smallSize"
        visible: (engines.small.ollama || false) && !(engines.small.in_use || false) && !engines.jobOf(engines.small).running
        text: engines.small.size || ""
    }

    Line {
        objectName: "smallInUse"
        visible: engines.small.in_use || false
        text: "Auto uses it when no Dexter server is fast enough."
    }

    Line {
        objectName: "smallMessage"
        text: engines.small.message || ""
        color: engines.theme.alert
    }

    Line {
        objectName: "ollamaMissing"
        text: engines.small.missing || ""
    }

    Job {
        objectName: "smallJob"
        job: engines.jobOf(engines.small)
        onCancelled: engines.cancelRequested("small")
    }

    RowLayout {
        spacing: 8
        visible: !engines.jobOf(engines.small).running

        GlassButton {
            objectName: "smallInstall"
            visible: (engines.small.ollama || false) && !(engines.small.in_use || false)
            theme: engines.theme
            label: "Download and use"
            primary: true
            onClicked: engines.installRequested("small")
        }

        GlassButton {
            objectName: "smallRemove"
            visible: engines.small.in_use || false
            theme: engines.theme
            label: "Stop using it"
            onClicked: engines.removeRequested("small")
        }

        GlassButton {
            objectName: "getOllama"
            visible: !(engines.small.ollama || false)
            theme: engines.theme
            label: "Get Ollama"
            onClicked: engines.linkOpened(engines.small.link || "")
        }
    }

    function jobOf(engine: var): var {
        return engine.job || ({
                running: false,
                step: "",
                fraction: -1
            });
    }

    component Line: Text {
        Layout.fillWidth: true
        visible: text !== ""
        color: engines.theme.text
        font.pixelSize: 13
        wrapMode: Text.WordWrap
    }

    // A download under way: its step, a bar when its share is known, Cancel.
    component Job: ColumnLayout {
        id: jobView
        property var job: ({})
        signal cancelled
        Layout.fillWidth: true
        visible: job.running || false
        spacing: 6

        Text {
            Layout.fillWidth: true
            text: (jobView.job.step || "") + ((jobView.job.fraction ?? -1) >= 0 ? " (" + Math.round(jobView.job.fraction * 100) + "%)" : "")
            color: engines.theme.text
            font.pixelSize: 13
            wrapMode: Text.WordWrap
        }

        RowLayout {
            Layout.fillWidth: true
            spacing: 10

            Rectangle {
                Layout.fillWidth: true
                implicitHeight: 6
                radius: 3
                color: engines.theme.track

                Rectangle {
                    visible: (jobView.job.fraction ?? -1) >= 0
                    width: parent.width * Math.max(0, Math.min(1, jobView.job.fraction ?? 0))
                    height: parent.height
                    radius: 3
                    color: engines.theme.accent
                }
            }

            GlassButton {
                objectName: "cancel"
                // Timing one step cannot be cancelled: it ends on its own.
                visible: jobView.job.cancellable !== false
                theme: engines.theme
                label: "Cancel"
                onClicked: jobView.cancelled()
            }
        }
    }
}
