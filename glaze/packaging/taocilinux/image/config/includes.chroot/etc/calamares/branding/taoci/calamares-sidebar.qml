/* Taoci GNU/Linux installer: the step list. Finished steps get a check, the current one the red marker. */
import io.calamares.ui 1.0
import io.calamares.core 1.0
import QtQuick 2.15
import QtQuick.Layouts 1.3

Rectangle {
    id: sideBar
    anchors.fill: parent
    color: Branding.styleString(Branding.SidebarBackground)

    readonly property color paper: Branding.styleString(Branding.SidebarText)
    readonly property color accent: Branding.styleString(Branding.SidebarBackgroundCurrent)
    readonly property color quiet: "#9A9386"

    ColumnLayout {
        anchors.fill: parent
        anchors.topMargin: 24
        anchors.bottomMargin: 16
        spacing: 0

        Image {
            Layout.leftMargin: 20
            Layout.bottomMargin: 24
            Layout.preferredWidth: 40
            Layout.preferredHeight: 40
            source: "file:" + Branding.imagePath(Branding.ProductLogo)
            sourceSize: Qt.size(80, 80)
            fillMode: Image.PreserveAspectFit
            smooth: true
        }

        Repeater {
            model: ViewManager
            Item {
                id: step
                readonly property bool current: index === ViewManager.currentStepIndex
                readonly property bool finished: index < ViewManager.currentStepIndex
                Layout.fillWidth: true
                Layout.preferredHeight: 36

                Rectangle {
                    visible: step.current
                    width: 4
                    height: 20
                    anchors.left: parent.left
                    anchors.verticalCenter: parent.verticalCenter
                    color: sideBar.accent
                }
                Text {
                    anchors.left: parent.left
                    anchors.leftMargin: 20
                    anchors.right: check.left
                    anchors.verticalCenter: parent.verticalCenter
                    text: display
                    elide: Text.ElideRight
                    color: step.current ? "#FFFFFF" : step.finished ? sideBar.paper : sideBar.quiet
                    font.family: "Inter"
                    font.pixelSize: 15
                    font.weight: step.current ? Font.DemiBold : Font.Normal
                }
                Text {
                    id: check
                    anchors.right: parent.right
                    anchors.rightMargin: 20
                    anchors.verticalCenter: parent.verticalCenter
                    text: step.finished ? "✓" : ""
                    color: sideBar.quiet
                    font.pixelSize: 14
                }
            }
        }

        Item { Layout.fillHeight: true }

        Text {
            Layout.leftMargin: 20
            text: qsTr("About")
            color: about.containsMouse ? "#FFFFFF" : sideBar.quiet
            font.family: "Inter"
            font.pixelSize: 13
            MouseArea {
                id: about
                anchors.fill: parent
                anchors.margins: -8
                hoverEnabled: true
                cursorShape: Qt.PointingHandCursor
                onClicked: debug.about()
            }
        }
    }
}
