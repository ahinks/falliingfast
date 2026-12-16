use cxx_qt_build::{CxxQtBuilder, QmlModule};

fn main() {
    CxxQtBuilder::new_qml_module(QmlModule::new("org.freefall.tray").qml_file("qml/Main.qml"))
        .qrc_resources(["qml/icons/tray.svg"])
        .qt_module("Gui")
        .qt_module("Widgets")
        .qt_module("Quick")
        .file("src/app.rs")
        .cpp_file("src/app.cpp")
        .build();
}
