// /usr/bin/systemctl while taoci-dinit is installed: ours when dinit runs the system, systemd's own otherwise.
// Also reached as poweroff, reboot, halt and shutdown, so the name it was called by is handed on.
#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>

int main(int argc, char **argv) {
    (void)argc;
    const char *real = "/usr/bin/systemctl.systemd";
    if (access("/run/taoci-dinit/active", F_OK) == 0) {
        setenv("TAOCI_CALLED_AS", argv[0], 1);
        execv("/usr/lib/taoci-dinit/systemctl", argv);
    }
    execv(real, argv);
    perror(real);
    return 127;
}
