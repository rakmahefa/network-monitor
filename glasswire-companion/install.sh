#!/usr/bin/env bash
# Installe le compagnon GlassWire dans le HOME de l'utilisateur. Aucun paquet
# système n'est installé, rien n'est modifié hors du répertoire personnel.
#
#   ./install.sh              installe tout et active le démon d'alertes
#   SKIP_SERVICE=1 ./install.sh   installe sans activer le service systemd
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PREFIX="${HOME}/.local"
LIB="${PREFIX}/lib/glasswire-companion"
BIN="${PREFIX}/bin"
APPLICATIONS="${PREFIX}/share/applications"
ICONS="${PREFIX}/share/icons"
UNITS="${HOME}/.config/systemd/user"

say() { printf '\033[1m==>\033[0m %s\n' "$*"; }

say "Installation du compagnon dans ${LIB}"
mkdir -p "${LIB}" "${BIN}" "${APPLICATIONS}" "${UNITS}"
rm -rf "${LIB}/glasswire"
cp -r "${HERE}/glasswire" "${LIB}/glasswire"
find "${LIB}/glasswire" -name '__pycache__' -type d -prune -exec rm -rf {} +
cp "${HERE}/run" "${LIB}/run"
chmod +x "${LIB}/run"

say "Lanceur ${BIN}/glasswire-companion"
cat > "${BIN}/glasswire-companion" <<EOF
#!/usr/bin/env bash
exec "${LIB}/run" "\$@"
EOF
chmod +x "${BIN}/glasswire-companion"

say "Icône Network Monitor"
for size in 16 22 24 32 48 64 128 256; do
    install -Dm644 "${HERE}/icons/hicolor/${size}x${size}/apps/network-monitor.png" \
        "${ICONS}/hicolor/${size}x${size}/apps/network-monitor.png"
done
install -Dm644 "${HERE}/icons/network-monitor.svg" \
    "${ICONS}/hicolor/scalable/apps/network-monitor.svg"
if command -v gtk-update-icon-cache >/dev/null; then
    gtk-update-icon-cache -q -t -f "${ICONS}/hicolor" >/dev/null 2>&1 || true
fi

say "Entrée de menu Network Monitor"
rm -f "${APPLICATIONS}/glasswire-companion.desktop"
cat > "${APPLICATIONS}/network-monitor.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Network Monitor
GenericName=Surveillance réseau
Comment=Trafic par application, appareils, historique et alertes
Exec=network-monitor
Icon=network-monitor
Terminal=false
Categories=System;Monitor;
Keywords=network;trafic;glasswire;vnstat;alertes;
StartupNotify=true
EOF
command -v desktop-file-validate >/dev/null && desktop-file-validate "${APPLICATIONS}/network-monitor.desktop"
if ! command -v network-monitor >/dev/null; then
    say "network-monitor introuvable : installez l'interface Rust avant d'utiliser le menu"
fi

say "Service utilisateur glasswire-alertd"
cat > "${UNITS}/glasswire-alertd.service" <<EOF
[Unit]
Description=GlassWire - alertes réseau (pic de trafic, nouvelles applications)
PartOf=graphical-session.target
After=graphical-session.target

[Service]
Type=simple
ExecStart="${LIB}/run" alertd
Restart=on-failure
RestartSec=5
Environment=PYTHONUNBUFFERED=1

[Install]
WantedBy=default.target
EOF

if [[ "${SKIP_SERVICE:-0}" != "1" ]] && command -v systemctl >/dev/null; then
    systemctl --user daemon-reload
    systemctl --user enable glasswire-alertd.service
    # restart : démarre le démon, ou remplace celui qui tourne avec l'ancien code.
    systemctl --user restart glasswire-alertd.service
    say "Démon actif : systemctl --user status glasswire-alertd"
else
    say "Service non activé (SKIP_SERVICE=1) : systemctl --user enable --now glasswire-alertd"
fi

say "Terminé. Interface : network-monitor · démon : systemctl --user status glasswire-alertd"
