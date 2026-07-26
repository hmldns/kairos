# kairos — build and install
#
#   make                 build (release)
#   make check           fmt + clippy + tests
#   make run             build and run
#   make demo            run at 60x, so every graduation density is visible
#                        in about 90 seconds instead of an hour and a half
#
#   make install         per-user:  ~/.local/bin, ~/.local/share, and a seeded
#                        ~/.config/kairos/config.toml (never overwritten)
#   make install-hypr    the window rules — where the window lands is the
#                        compositor's business, not the app's
#   make install-system  system-wide: /usr/local/bin, /etc/kairos  (needs root)
#   make uninstall       remove a per-user install; leaves your config alone
#   make clean           cargo clean
#
# Override paths as usual:  make install PREFIX=/opt/kairos

CARGO      ?= cargo
PREFIX     ?= $(HOME)/.local
SYSPREFIX  ?= /usr/local
SYSCONFDIR ?= /etc
DESTDIR    ?=

BIN     := target/release/kairos
CONFIG  := install/config.toml
DESKTOP := install/kairos.desktop

# Everything the binary is compiled from, so `make` is a no-op when nothing
# changed. install/config.toml is in here because it is include_str!'d.
SOURCES := $(wildcard src/*.rs src/pages/*.rs) Cargo.toml Cargo.lock $(CONFIG) \
           assets/JetBrainsMono-Thin.ttf assets/JetBrainsMono-Medium.ttf

.PHONY: all build check fmt lint test run demo install install-hypr \
        install-system uninstall uninstall-system clean help

all: build

build: $(BIN)

$(BIN): $(SOURCES)
	$(CARGO) build --release

check: fmt lint test

fmt:
	$(CARGO) fmt --check

lint:
	$(CARGO) clippy --all-targets -- -D warnings

test:
	$(CARGO) test

run: $(BIN)
	$(BIN)

# All four graduation densities and their crossfades in about 90 seconds.
demo: $(BIN)
	$(BIN) --start 45m --time-scale 60 --page dial

# --- per-user install -------------------------------------------------------
#
# The config is *seeded*, never overwritten: it is yours once it exists. To take
# the shipped defaults again, delete it and re-run, or diff against
# install/config.toml.

install: $(BIN)
	install -Dm755 $(BIN) $(DESTDIR)$(PREFIX)/bin/kairos
	install -Dm644 $(DESKTOP) $(DESTDIR)$(PREFIX)/share/applications/kairos.desktop
	install -Dm644 $(CONFIG) $(DESTDIR)$(PREFIX)/share/kairos/config.toml
	@config="$(DESTDIR)$${XDG_CONFIG_HOME:-$(HOME)/.config}/kairos/config.toml"; \
	if [ -e "$$config" ]; then \
	  echo "keeping existing $$config"; \
	  echo "  (shipped defaults: $(DESTDIR)$(PREFIX)/share/kairos/config.toml)"; \
	else \
	  install -Dm644 $(CONFIG) "$$config"; \
	  echo "wrote $$config"; \
	fi
	@echo
	@echo "installed to $(DESTDIR)$(PREFIX)/bin/kairos"
	@case ":$$PATH:" in *":$(PREFIX)/bin:"*) ;; \
	  *) echo "note: $(PREFIX)/bin is not on your PATH";; esac

uninstall:
	rm -f $(DESTDIR)$(PREFIX)/bin/kairos
	rm -f $(DESTDIR)$(PREFIX)/share/applications/kairos.desktop
	rm -f $(DESTDIR)$(PREFIX)/share/kairos/config.toml
	rm -f $(DESTDIR)$(HYPRDIR)/apps/kairos.conf
	rm -f $(DESTDIR)$(HYPRDIR)/apps/kairos-focus-bouncer.sh
	@echo "left your config and saved state alone; remove by hand if you want:"
	@echo "  $${XDG_CONFIG_HOME:-$(HOME)/.config}/kairos"
	@echo "  $${XDG_STATE_HOME:-$(HOME)/.local/state}/kairos"

# --- Hyprland rules ---------------------------------------------------------
#
# Placing the window is the compositor's job: rules are applied when the window
# is mapped, so there is no race and no polling. Prefer this over the app's own
# `[window]` placement.
#
# Follows Omarchy's cascade — one file per app under `hypr/apps/`, the same
# shape as its own default/hypr/apps/*.conf — sourced from your personal
# windows.conf, which Hyprland reads after Omarchy's defaults so it wins.

HYPRDIR  ?= $(HOME)/.config/hypr
HYPRAPP  := $(DESTDIR)$(HYPRDIR)/apps/kairos.conf
HYPRUSER := $(DESTDIR)$(HYPRDIR)/windows.conf
HYPRLINE := source = ~/.config/hypr/apps/kairos.conf

install-hypr:
	install -Dm644 install/apps/kairos.conf $(HYPRAPP)
	@echo "wrote $(HYPRAPP)"
	install -Dm755 install/apps/kairos-focus-bouncer.sh \
	  $(DESTDIR)$(HYPRDIR)/apps/kairos-focus-bouncer.sh
	@echo "wrote $(DESTDIR)$(HYPRDIR)/apps/kairos-focus-bouncer.sh (started by kairos.conf; comment out to disable)"
	@if grep -qs 'apps/kairos.conf' "$(HYPRUSER)"; then \
	  echo "already sourced from $(HYPRUSER)"; \
	else \
	  touch "$(HYPRUSER)"; \
	  printf '\n# Focus timer (kairos)\n%s\n' '$(HYPRLINE)' >> "$(HYPRUSER)"; \
	  echo "appended to $(HYPRUSER):"; \
	  echo "    $(HYPRLINE)"; \
	fi
	@echo
	@echo "reload with: hyprctl reload"
	@echo "this file is the only thing that places the window; kairos itself"
	@echo "sets nothing but its initial size."

# --- system-wide install ----------------------------------------------------
#
# Puts the defaults in /etc/kairos/config.toml, which kairos reads as a layer
# *under* each user's own config. That is the point of this target: set the
# defaults for the machine without touching anyone's personal settings.

install-system: $(BIN)
	install -Dm755 $(BIN) $(DESTDIR)$(SYSPREFIX)/bin/kairos
	install -Dm644 $(DESKTOP) $(DESTDIR)$(SYSPREFIX)/share/applications/kairos.desktop
	install -Dm644 $(CONFIG) $(DESTDIR)$(SYSCONFDIR)/kairos/config.toml
	@echo
	@echo "installed system-wide."
	@echo "$(DESTDIR)$(SYSCONFDIR)/kairos/config.toml is the machine default;"
	@echo "each user's ~/.config/kairos/config.toml overrides it key by key."

uninstall-system:
	rm -f $(DESTDIR)$(SYSPREFIX)/bin/kairos
	rm -f $(DESTDIR)$(SYSPREFIX)/share/applications/kairos.desktop
	rm -f $(DESTDIR)$(SYSCONFDIR)/kairos/config.toml

clean:
	$(CARGO) clean

help:
	@sed -n '1,12p' $(MAKEFILE_LIST) | sed 's/^# \{0,1\}//'
