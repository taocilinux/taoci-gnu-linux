"""Entry icons on a 24 grid. Tools are line signs, other systems are pots. No other system's logo is used."""
LINE = 'fill="none" stroke="{c}" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"'
LINES = {
    'submenu':  '<path d="M5 7h14M5 12h14M5 17h9"/>',
    'snapshots': '<circle cx="12" cy="12" r="8"/><path d="M12 7.5V12l3 2.2"/>',
    'windows':  '<rect x="4" y="5" width="16" height="14" rx="1.5"/><path d="M4 9.5h16"/>',
    'macos':    '<rect x="5" y="5" width="14" height="10" rx="1.5"/><path d="M3 19h18"/>',
    'uefi':     '<rect x="7" y="7" width="10" height="10" rx="1"/><path d="M10 3.5V7M14 3.5V7M10 17v3.5M14 17v3.5'
                'M3.5 10H7M3.5 14H7M17 10h3.5M17 14h3.5"/>',
    'memtest':  '<path d="M3.5 7h17v9h-17zM7 16v3M12 16v3M17 16v3M8 10v3M12 10v3M16 10v3"/>',
    'safe':     '<path d="M12 3.5l7.5 3v5c0 4.500-3 7.500-7.500 9c-4.500-1.500-7.500-4.500-7.500-9v-5z"/>',
    'ram':      '<path d="M12 4v11M7.500 10.500L12 15l4.500-4.500M5 20h14"/>',
}
POTS = {
    'bowl':   '<path d="M2.500 7.500h19c0 5.500-3 8.700-6.500 10V20.500H9V17.500c-3.500-1.300-6.500-4.500-6.500-10z"/>',
    'jar':    '<path d="M10.500 2h3v1.500h2.500v2.500h-8V3.500h2.500zM8 7.200h8c3 1.500 4.500 4 4.500 6.500 0 3.500-2 6.500-4.500 8.300H8c-2.500-1.800-4.500-4.800-4.500-8.300 0-2.500 1.500-5 4.500-6.500z"/>',
    'cup':    '<path fill-rule="evenodd" d="M3 6h14v2h1.500a3.700 3.700 0 0 1 0 7.500h-2.200c-.8 2-2.300 3.300-4.300 3.900V21H8v-1.600c-3-.9-5-3.900-5-8.400zM17 10v3.500h1.300a1.750 1.750 0 0 0 0-3.500z"/>',
    'teapot': '<path d="M10.500 3h3v2h2.500v2H8V5h2.500zM7.500 8.200h9c.8.4 1.500.9 2 1.600l2.500-1.800h1.500l-3 6.500c-.5 2.500-1.700 4.300-3.300 5.500v1H8v-1c-1.800-1.300-3-3.300-3.300-5.800C2.800 13.700 1.500 12.400 1.500 10.700c0-1.400 1-2.500 2.700-2.500z"/>',
    'vase':   '<path d="M9 2h6v2l-1.200 1v2.200c3 .8 4.700 2.800 4.700 5.300 0 3.500-2.500 5.500-3 9.500h-7c-.5-4-3-6-3-9.500 0-2.500 1.700-4.500 4.700-5.300V5L9 4z"/>',
    'gourd':  '<path d="M10.500 1.500h3v2.200c1.800.6 3 2 3 3.900 0 1.300-.6 2.400-1.500 3.200 2.700 1 4.500 3.100 4.500 5.600 0 2.200-1.400 4.200-3.500 5.600H8c-2.100-1.400-3.500-3.400-3.500-5.600 0-2.500 1.800-4.600 4.500-5.600-.9-.8-1.500-1.900-1.500-3.200 0-1.900 1.200-3.300 3-3.900z"/>',
    'censer': '<path d="M4 3h3v4h10V3h3v5.500h1v2.500c0 3-1.700 5.200-4 6.300l1 4.700h-3l-1-4h-4l-1 4H6l1-4.700c-2.300-1.100-4-3.300-4-6.300V8.500h1z"/>',
    'flask':  '<path fill-rule="evenodd" d="M10 1.500h4v4a8.200 8.200 0 0 1 2 14.700v1.800H8v-1.800a8.200 8.200 0 0 1 2-14.700zM12 10.200a3.200 3.200 0 1 0 0 6.400 3.200 3.200 0 0 0 0-6.400z"/>',
    'bottle': '<path d="M9.500 1.500h5v2.200h-1v4.800c2.500 1 4 3 4 5.500V22h-11v-8c0-2.500 1.500-4.500 4-5.500V3.700h-1z"/>',
    'beaker': '<path d="M5 3h14l-2 18.500H7z"/>',
    'amphora': '<path fill-rule="evenodd" d="M8.500 2h7v1.800h2.300c2.200 0 3.200 2 2.700 4-.4 1.700-1.600 2.700-3 3.100-.3 4-1.700 6.700-3.500 8.300l1 1.300V22H9v-1.500l1-1.300c-1.800-1.600-3.200-4.300-3.500-8.300-1.400-.4-2.600-1.400-3-3.100-.5-2 .5-4 2.700-4h2.300zM8 6H6.200c-.7 0-.9.700-.7 1.500.1.500.5.900 1 1.200C6.700 7.700 7.200 6.800 8 6zM16 6c.8.8 1.300 1.700 1.500 2.700.5-.3.900-.7 1-1.200.2-.8 0-1.500-.7-1.500z"/>',
    'plate':  '<path d="M1.500 7h21c-.5 3.500-3.500 6-7.500 6.700l1.500 6.800h-9L9 13.700C5 13 2 10.500 1.500 7z"/>',
}
# GRUB class -> pot. os-prober makes the class from the first word of the system's name.
SYSTEMS = {
    'bowl': 'gnu-linux os', 'jar': 'debian', 'cup': 'ubuntu', 'teapot': 'fedora', 'vase': 'arch',
    'censer': 'opensuse suse', 'gourd': 'linuxmint', 'amphora': 'gentoo', 'bottle': 'manjaro endeavouros cachyos',
    'flask': 'nixos', 'beaker': 'pop elementary zorin', 'plate': 'redhat centos rocky almalinux',
}
CLASSES = {**{k: k for k in LINES}, 'macosx': 'macos', 'osx': 'macos', 'darwin': 'macos', 'recovery': 'safe',
           'memtest86': 'memtest', **{c: p for p, cs in SYSTEMS.items() for c in cs.split()}, 'taoci': 'taoci'}

def glyph(name, c, symbol):
    if name == 'taoci':
        return f'<g transform="translate(.6 .4) scale(.089)" fill="{c}">{symbol}</g>'
    if name in LINES:
        return f'<g {LINE.format(c=c)}>{LINES[name]}</g>'
    return f'<g fill="{c}">{POTS[name]}</g>'
