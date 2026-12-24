#!/usr/bin/env python3
"""The same design for the live image: copy the theme there, and draw the 640x480 picture of the BIOS boot screen.

    live.py                 run after draw.py and fonts.sh
"""
import shutil
import numpy as np
import draw
from draw import CHAR, OUT, REPO, SLABS, WORDMARK, carved, hexc, save, slab, svg

BOOT = REPO / 'glaze/packaging/taocilinux/image/config/bootloaders'
EDGE = 19 * 8                                        # the menu's text column 19, see stdmenu.cfg

def put(pic, top, x, y):
    h, w = top.shape[:2]; a = top[..., 3:]; pic[y:y + h, x:x + w] = top[..., :3] * a + pic[y:y + h, x:x + w] * (1 - a)

if __name__ == '__main__':
    live = BOOT / 'grub-pc/live-theme'
    shutil.rmtree(live, ignore_errors=True); shutil.copytree(OUT, live)
    pic = np.zeros((480, 640, 3)) + hexc(CHAR); a = EDGE / SLABS['narrow']
    s = slab(SLABS['narrow'], a, 480); pic[:, :s.shape[1]] = s
    c = carved(a, 250, 22); put(pic, c, (EDGE - c.shape[1]) // 2 - 2, (480 - c.shape[0]) // 2)
    put(pic, svg(WORDMARK, (20, 18, 690, 212), 176, 54), EDGE + 40, 76)
    save(pic, BOOT / 'syslinux_common/splash.png')
