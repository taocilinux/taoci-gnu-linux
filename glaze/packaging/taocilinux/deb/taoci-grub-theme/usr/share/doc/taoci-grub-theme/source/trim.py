"""trim.py <mono.pf2>: cut the letters to a tighter line (1.0 + 0.3 em), so 24 rows fit in the theme's box."""
import struct, sys
b = open(sys.argv[1], 'rb').read(); sec, p = [], 0
while b[p:p + 4] != b'DATA':
    n = struct.unpack('>I', b[p + 4:p + 8])[0]; sec.append((b[p:p + 4], b[p + 8:p + 8 + n])); p += 8 + n
px = struct.unpack('>H', dict(sec)[b'PTSZ'])[0]; asc, desc = px, round(px * .3); index = dict(sec)[b'CHIX']; glyphs = []
for i in range(0, len(index), 9):
    code, _, o = struct.unpack('>IBI', index[i:i + 9]); w, h, x, y, dw = struct.unpack('>HHhhh', b[o:o + 10])
    bits = ''.join(f'{c:08b}' for c in b[o + 10:o + 10 + (w * h + 7) // 8]); rows = [bits[r * w:r * w + w] for r in range(h)]
    top = y + h; cut = max(top - asc, 0); low = max(-desc - y, 0); rows = rows[cut:h - low]
    bits = ''.join(rows); bits += '0' * (-len(bits) % 8)
    glyphs.append((code, struct.pack('>HHhhh', w, len(rows), x, y + low, dw) + bytes(int(bits[k:k + 8], 2) for k in range(0, len(bits), 8))))
new = {b'ASCE': asc, b'DESC': desc, b'MAXH': asc + desc}
head = b''.join(k + struct.pack('>I', len(v)) + (struct.pack('>H', new[k]) if k in new else v) for k, v in sec if k != b'CHIX')
at = len(head) + 8 + 9 * len(glyphs) + 8; idx = data = b''
for code, g in glyphs: idx += struct.pack('>IBI', code, 0, at + len(data)); data += g
open(sys.argv[1], 'wb').write(head + b'CHIX' + struct.pack('>I', len(idx)) + idx + b'DATA' + b'\xff' * 4 + data)
