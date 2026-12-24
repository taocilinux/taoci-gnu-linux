/* Taoci GNU/Linux installer slideshow (Calamares slideshowAPI 2). */
import QtQuick 2.15
import calamares.slideshow 1.0

Presentation {
    id: presentation

    function nextSlide() { presentation.goToNextSlide(); }

    Timer {
        interval: 12000
        running: presentation.activatedInCalamares
        repeat: true
        onTriggered: nextSlide()
    }

    Rectangle {
        anchors.fill: parent
        color: "#F5F2EA"
        z: -1
    }

    component TaociSlide: Slide {
        property string heading: ""
        property string body: ""

        Column {
            anchors.left: parent.left
            anchors.leftMargin: 40
            anchors.verticalCenter: parent.verticalCenter
            width: Math.min(parent.width - 80, 520)
            spacing: 16

            Text {
                width: parent.width
                text: heading
                color: "#2B2926"
                font.family: "Inter"
                font.pixelSize: 32
                font.weight: Font.DemiBold
                font.letterSpacing: -0.5
                wrapMode: Text.WordWrap
            }
            Text {
                width: parent.width
                text: body
                color: "#6B655C"
                font.family: "Inter"
                font.pixelSize: 16
                lineHeight: 1.45
                wrapMode: Text.WordWrap
            }
        }
    }

    TaociSlide {
        heading: "Copying Taoci to your disk"
        body: "This is the same system you tried in the live session. If you picked another desktop, it is downloaded near the end."
    }
    TaociSlide {
        heading: "Glaze"
        body: "Open apps from the Start menu and switch between them on the taskbar. Glaze Settings changes the theme, the taskbar and the wallpaper."
    }
    TaociSlide {
        heading: "Apps"
        body: "Firefox, Files, Terminal, Text, Viewer, Calculator and Monitor are installed. The Taoci Store has more, including apps from Flathub."
    }
    TaociSlide {
        heading: "After the restart"
        body: "Log in with the account you just made, it can use sudo. With Secure Boot on, a blue screen comes first: choose Enroll MOK, Continue, Yes, type the password taoci, then Reboot."
    }

    function onActivate() { presentation.currentSlide = 0; }
    function onLeave() { }
}
