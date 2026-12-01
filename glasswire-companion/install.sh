#!/usr/bin/env bash
# Installe la page System Monitor GlassWire et le compagnon dans le HOME de
# l'utilisateur. Aucun paquet système n'est installé, rien n'est modifié hors
# du répertoire personnel.
#
#   ./install.sh              installe tout et active le démon d'alertes
#   SKIP_SERVICE=1 ./install.sh   installe sans activer le service systemd
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PREFIX="${HOME}/.local"
LIB="${PREFIX}/lib/glasswire-companion"
BIN="${PREFIX}/bin"
APPLICATIONS="${PREFIX}/share/applications"
PAGES="${PREFIX}/share/plasma-systemmonitor"
UNITS="${HOME}/.config/systemd/user"

say() { printf '\033[1m==>\033[0m %s\n' "$*"; }

say "Installation du compagnon dans ${LIB}"
mkdir -p "${LIB}" "${BIN}" "${APPLICATIONS}" "${PAGES}" "${UNITS}"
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

say "Page System Monitor ${PAGES}/glasswire.page"
cp "${HERE}/../glasswire.page" "${PAGES}/glasswire.page"

say "Entrée de menu GlassWire"
cat > "${APPLICATIONS}/glasswire-companion.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=GlassWire
GenericName=Surveillance réseau
Comment=Alertes de trafic, historique vnstat et appareils du réseau
Exec="${LIB}/run" app
Icon=network-wired
Terminal=false
Categories=System;Monitor;
Keywords=network;trafic;glasswire;vnstat;alertes;
StartupNotify=true
EOF
command -v desktop-file-validate >/dev/null && desktop-file-validate "${APPLICATIONS}/glasswire-companion.desktop"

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
    systemctl --user enable --now glasswire-alertd.service
    say "Démon actif : systemctl --user status glasswire-alertd"
else
    say "Service non activé (SKIP_SERVICE=1) : systemctl --user enable --now glasswire-alertd"
fi

say "Terminé. Lancement : glasswire-companion app"
say "Page : System Monitor → page « GlassWire »"
