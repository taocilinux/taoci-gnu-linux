#!/bin/bash
# Make the theme's PF2 fonts. Needs grub-common, gettext and the Debian packages fonts-sn-pro,
# fonts-jetbrains-mono and fonts-noto-cjk. The sizes match SIZES in draw.py.
#   fonts.sh [theme folder]
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
out=${1:-$here/../../../grub/themes/taoci}
find_font() { find "${FONTS:-/usr/share/fonts}" -name "$1" -print -quit | grep . || { echo "missing font $1" >&2; exit 1; }; }
menu=$(find_font 'SNPro-Semibold.otf') small=$(find_font 'SNPro-Medium.otf') mono=$(find_font 'JetBrainsMono-Medium.*tf')
cjk=$(find_font 'NotoSansCJK-Bold.ttc')

# Letters SN Pro does not have: the key help from GRUB's own translations, and the words that menu entries use in
# Chinese, Japanese and Korean. Anything else comes from GRUB's built-in 16 px font.
chars=$(mktemp); trap 'rm -f "$chars"' EXIT
echo '的高级选项使用恢复模式系统引导于在固件设置内存测试快照其他内核安全图形 進階選項復原模式韌體設定記憶體測試快照核心於' \
     '詳細高度なオプションリカバリーモードで起動ファームウェア設定メモリテストスナップショット' \
     '고급 설정 옵션 복구 모드 사용 펌웨어 메모리 검사 스냅샷 에 있는' > "$chars"
for mo in /usr/share/locale/{ja,ko,zh_CN,zh_TW}/LC_MESSAGES/grub.mo; do
  msgunfmt --no-wrap "$mo" | grep -A1 '^msgid "enter: boot' >> "$chars" || true
done
cjk_letters=$(python3 -c 'import sys; print(",".join(hex(ord(c)) + "-" + hex(ord(c)) for c in sorted(set(open(sys.argv[1], encoding="utf-8").read())) if ord(c) >= 0x2e80))' "$chars")
latin=0x20-0x7e,0xa0-0x17f,0x180-0x24f,0x400-0x4ff,0x1e00-0x1eff,0x2010-0x2027,0x2030-0x203a,0x20ac-0x20ac,0x2122-0x2122
box=0x20-0x7e,0xa0-0x17f,0x400-0x45f,0x2010-0x2026,0x2190-0x2193,0x2500-0x257f
while read -r px s m; do
  d=$out/$px; mkdir -p "$d"
  grub-mkfont -n "Taoci Menu"  -s "$px" -r $latin -o "$d/menu.pf2" "$menu"
  grub-mkfont -n "Taoci Small" -s "$s" -r $latin -o "$d/small.pf2" "$small"
  grub-mkfont -n "Taoci Mono"  -s "$m" -r $box -o "$d/mono.pf2" "$mono"
  python3 "$here/trim.py" "$d/mono.pf2"
  # same height as the menu font, so GRUB prefers these over its 16 px font
  read -r asc desc < <(python3 - "$d/menu.pf2" <<'PY'
import sys, struct
b = open(sys.argv[1], 'rb').read()
g = lambda k: struct.unpack('>H', b[b.index(k) + 8:b.index(k) + 10])[0]
print(g(b'ASCE'), g(b'DESC'))
PY
)
  grub-mkfont -n "Taoci More" -s "$px" -c "$asc" -d "$desc" -r "$cjk_letters" -o "$d/more.pf2" "$cjk"
done <<'S'
19 15 14
22 17 17
26 20 20
34 26 25
43 33 33
52 40 40
S
