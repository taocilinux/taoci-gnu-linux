# make            build the two C programs
# make check      translator tests, no root needed
# make install DESTDIR=...
CFLAGS ?= -O2 -g
CFLAGS += -Wall -Wextra -Wno-format-truncation -Wno-stringop-truncation
LIB = $(DESTDIR)/usr/lib/taoci-dinit

all: build/unit-exec build/systemctl

build/unit-exec: src/unit-exec.c
	@mkdir -p build
	$(CC) $(CFLAGS) $(LDFLAGS) -o $@ $< -lpam

build/systemctl: src/systemctl.c
	@mkdir -p build
	$(CC) $(CFLAGS) $(LDFLAGS) -o $@ $<

check:
	python3 -B -m unittest discover -s tests -p 'test_*.py'

install: all
	install -d $(LIB)/unitlib $(DESTDIR)/usr/bin $(DESTDIR)/usr/sbin $(DESTDIR)/usr/lib/dinit $(DESTDIR)/usr/lib/dinit.d $(DESTDIR)/etc/dinit.d $(DESTDIR)/etc/grub.d
	install -m755 build/unit-exec sbin/systemctl sbin/taoci-managerd sbin/unit2dinit lib/init lib/generate lib/rescue-shell lib/import-credentials $(LIB)/
	install -m644 unitlib/*.py $(LIB)/unitlib/
	cp -a units $(LIB)/
	install -m755 build/systemctl $(DESTDIR)/usr/bin/systemctl
	ln -sf ../lib/taoci-dinit/unit2dinit $(DESTDIR)/usr/bin/unit2dinit
	ln -sf ../lib/taoci-dinit/init $(DESTDIR)/usr/sbin/init
	install -m755 lib/shutdown-hook $(DESTDIR)/usr/lib/dinit/shutdown-hook
	install -m755 grub/11_taoci_systemd $(DESTDIR)/etc/grub.d/

.PHONY: all check install
