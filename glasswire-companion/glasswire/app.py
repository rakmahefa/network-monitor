"""Interface graphique du compagnon GlassWire."""

import subprocess
import sys

from PySide6.QtCore import QThread, Qt, QTimer, Signal
from PySide6.QtGui import QIcon
from PySide6.QtWidgets import (
    QApplication,
    QCheckBox,
    QComboBox,
    QDoubleSpinBox,
    QFormLayout,
    QFrame,
    QGroupBox,
    QHBoxLayout,
    QHeaderView,
    QLabel,
    QMainWindow,
    QPushButton,
    QSpinBox,
    QTabWidget,
    QTableWidget,
    QTableWidgetItem,
    QVBoxLayout,
    QWidget,
)

from . import config as cfg
from . import lan, vnstat_history
from .charts import BarChart
from .util import fmt_bytes, fmt_time, now_iso

SERVICE = "glasswire-alertd.service"


def _card(title, value=""):
    frame = QFrame()
    frame.setFrameShape(QFrame.Shape.StyledPanel)
    layout = QVBoxLayout(frame)
    layout.setContentsMargins(12, 8, 12, 8)
    layout.setSpacing(2)
    caption = QLabel(title)
    caption.setStyleSheet("color: palette(mid); font-size: 11px;")
    number = QLabel(value)
    number.setStyleSheet("font-size: 18px; font-weight: 600;")
    number.setTextInteractionFlags(Qt.TextInteractionFlag.TextSelectableByMouse)
    layout.addWidget(caption)
    layout.addWidget(number)
    frame.value_label = number
    return frame


def _table(headers):
    table = QTableWidget(0, len(headers))
    table.setHorizontalHeaderLabels(headers)
    table.verticalHeader().setVisible(False)
    table.setEditTriggers(QTableWidget.EditTrigger.NoEditTriggers)
    table.setSelectionBehavior(QTableWidget.SelectionBehavior.SelectRows)
    table.setAlternatingRowColors(True)
    table.horizontalHeader().setSectionResizeMode(QHeaderView.ResizeMode.Stretch)
    return table


class AlertsTab(QWidget):
    def __init__(self, parent=None):
        super().__init__(parent)
        self.config = cfg.load_config()
        layout = QVBoxLayout(self)

        box = QGroupBox("Détection")
        form = QFormLayout(box)
        alerts = self.config["alerts"]

        self.enabled = QCheckBox("Alertes actives")
        self.enabled.setChecked(bool(alerts.get("enabled", True)))
        form.addRow(self.enabled)

        self.spike = QDoubleSpinBox()
        self.spike.setRange(0.1, 1000.0)
        self.spike.setSingleStep(0.5)
        self.spike.setDecimals(1)
        self.spike.setSuffix(" Mo/s")
        self.spike.setValue(float(alerts.get("spike_mb_per_s", 3.0)))
        form.addRow("Seuil de pic de trafic :", self.spike)

        self.samples = QSpinBox()
        self.samples.setRange(1, 30)
        self.samples.setSuffix(" échantillon(s) de 2 s")
        self.samples.setValue(int(alerts.get("spike_samples", 2)))
        form.addRow("Durée avant alerte :", self.samples)

        self.cooldown = QSpinBox()
        self.cooldown.setRange(1, 1440)
        self.cooldown.setSuffix(" min")
        self.cooldown.setValue(max(int(float(alerts.get("cooldown_s", 300)) // 60), 1))
        form.addRow("Délai entre deux alertes :", self.cooldown)

        self.new_apps = QCheckBox("Signaler chaque nouvelle application connectée")
        self.new_apps.setChecked(bool(alerts.get("notify_new_apps", True)))
        form.addRow(self.new_apps)

        self.min_bytes = QDoubleSpinBox()
        self.min_bytes.setRange(1.0, 10240.0)
        self.min_bytes.setDecimals(0)
        self.min_bytes.setSuffix(" Ko / 2 s")
        self.min_bytes.setRange(0.5, 10240.0)
        self.min_bytes.setValue(float(alerts.get("min_app_bytes", 4096)) / 1024)
        form.addRow("Trafic minimal pour une app :", self.min_bytes)

        layout.addWidget(box)

        buttons = QHBoxLayout()
        self.save = QPushButton("Enregistrer et redémarrer le service")
        self.save.clicked.connect(self._save)
        self.test = QPushButton("Tester une notification")
        self.test.clicked.connect(self._test)
        buttons.addWidget(self.save)
        buttons.addWidget(self.test)
        buttons.addStretch(1)
        layout.addLayout(buttons)

        self.status = QLabel()
        self.status.setWordWrap(True)
        layout.addWidget(self.status)

        layout.addWidget(QLabel("Événements récents"))
        self.events = _table(["Heure", "Type", "Détail"])
        layout.addWidget(self.events, 1)

        bottom = QHBoxLayout()
        self.clear = QPushButton("Vider le journal")
        self.clear.clicked.connect(self._clear)
        bottom.addWidget(self.clear)
        bottom.addStretch(1)
        layout.addLayout(bottom)

        self._refresh_status()
        self._refresh_events()

        self.timer = QTimer(self)
        self.timer.timeout.connect(self._refresh_events)
        self.timer.start(5000)

    def _service_state(self):
        try:
            active = subprocess.run(
                ["systemctl", "--user", "is-active", SERVICE], capture_output=True, text=True, timeout=5
            ).stdout.strip()
            enabled = subprocess.run(
                ["systemctl", "--user", "is-enabled", SERVICE], capture_output=True, text=True, timeout=5
            ).stdout.strip()
            return active or "inconnu", enabled or "inconnu"
        except (OSError, subprocess.SubprocessError):
            return "inconnu", "inconnu"

    def _refresh_status(self):
        active, enabled = self._service_state()
        color = "#27ae60" if active == "active" else "#c0392b"
        self.status.setText(
            f'Service <b>{SERVICE}</b> : <span style="color:{color}">{active}</span> · démarrage automatique : {enabled}'
        )

    def _refresh_events(self):
        events = cfg.read_events(80)
        self.events.setRowCount(len(events))
        for row, event in enumerate(events):
            kind = event.get("type", "?")
            if kind == "spike":
                detail = (
                    f"Pic à ↓ {fmt_bytes(event.get('down_bps', 0))}/s · ↑ {fmt_bytes(event.get('up_bps', 0))}/s"
                    f" (seuil {event.get('threshold_mb_s', '?')} Mo/s)"
                )
                label = "Pic de trafic"
            else:
                detail = f"{event.get('app', '?')} · {fmt_bytes(event.get('bytes', 0))} en 2 s"
                label = "Nouvelle application"
            self.events.setItem(row, 0, QTableWidgetItem(fmt_time(event.get("ts", ""))))
            self.events.setItem(row, 1, QTableWidgetItem(label))
            self.events.setItem(row, 2, QTableWidgetItem(detail))

    def _save(self):
        alerts = self.config["alerts"]
        alerts["enabled"] = self.enabled.isChecked()
        alerts["spike_mb_per_s"] = round(self.spike.value(), 2)
        alerts["spike_samples"] = self.samples.value()
        alerts["cooldown_s"] = self.cooldown.value() * 60
        alerts["notify_new_apps"] = self.new_apps.isChecked()
        alerts["min_app_bytes"] = int(self.min_bytes.value() * 1024)
        cfg.save_config(self.config)
        try:
            subprocess.run(["systemctl", "--user", "restart", SERVICE], check=False, timeout=15)
        except (OSError, subprocess.SubprocessError):
            pass
        self._refresh_status()

    def _test(self):
        try:
            subprocess.run(
                [
                    "notify-send",
                    "--app-name=GlassWire",
                    "--icon=network-wired",
                    "GlassWire",
                    "Les notifications fonctionnent.",
                ],
                check=False,
                timeout=5,
            )
        except (OSError, subprocess.SubprocessError):
            pass

    def _clear(self):
        try:
            cfg.EVENTS_FILE.write_text("", encoding="utf-8")
        except OSError:
            pass
        self._refresh_events()


class HistoryTab(QWidget):
    def __init__(self, parent=None):
        super().__init__(parent)
        self._data = {"days": [], "months": []}
        layout = QVBoxLayout(self)

        cards = QHBoxLayout()
        self.card_today = _card("Aujourd'hui")
        self.card_yesterday = _card("Hier")
        self.card_month = _card("Ce mois")
        self.card_total = _card("Total 12 mois")
        for card in (self.card_today, self.card_yesterday, self.card_month, self.card_total):
            cards.addWidget(card)
        layout.addLayout(cards)

        controls = QHBoxLayout()
        self.period = QComboBox()
        self.period.addItems(["30 derniers jours", "12 derniers mois"])
        self.period.currentIndexChanged.connect(self._render)
        self.refresh_button = QPushButton("Actualiser")
        self.refresh_button.clicked.connect(self.refresh)
        self.interfaces = QLabel()
        self.interfaces.setStyleSheet("color: palette(mid);")
        controls.addWidget(self.period)
        controls.addWidget(self.refresh_button)
        controls.addWidget(self.interfaces)
        controls.addStretch(1)
        layout.addLayout(controls)

        self.chart = BarChart()
        layout.addWidget(self.chart, 1)

        self.table = _table(["Période", "Reçu", "Envoyé", "Total"])
        layout.addWidget(self.table, 1)

        self.error = QLabel()
        self.error.setStyleSheet("color: #c0392b;")
        layout.addWidget(self.error)

        self.refresh()

    def refresh(self):
        try:
            self._data = vnstat_history.history()
        except vnstat_history.VnstatError as error:
            self.error.setText(f"vnstat : {error}")
            return
        self.error.clear()
        stats = vnstat_history.summary(self._data)
        self.card_today.value_label.setText(fmt_bytes(stats["today"]["rx"] + stats["today"]["tx"]))
        self.card_yesterday.value_label.setText(
            fmt_bytes(stats["yesterday"]["rx"] + stats["yesterday"]["tx"])
        )
        self.card_month.value_label.setText(fmt_bytes(stats["month"]["rx"] + stats["month"]["tx"]))
        self.card_total.value_label.setText(fmt_bytes(stats["total"]))
        self.interfaces.setText(
            "Interfaces : " + ", ".join(self._data.get("interfaces", [])) if self._data.get("interfaces") else ""
        )
        self._render()

    def _render(self):
        months = self.period.currentIndex() == 1
        rows = self._data["months"] if months else self._data["days"]
        self.chart.set_rows(list(reversed(rows)))
        self.table.setRowCount(len(rows))
        for index, row in enumerate(rows):
            total = row["rx"] + row["tx"]
            self.table.setItem(index, 0, QTableWidgetItem(row["label"]))
            self.table.setItem(index, 1, QTableWidgetItem(fmt_bytes(row["rx"])))
            self.table.setItem(index, 2, QTableWidgetItem(fmt_bytes(row["tx"])))
            self.table.setItem(index, 3, QTableWidgetItem(fmt_bytes(total)))


class DevicesWorker(QThread):
    """Lecture des voisins hors du fil graphique (ip neigh + DNS)."""

    finished_read = Signal(list, str)

    def __init__(self, scan=False, parent=None):
        super().__init__(parent)
        self.scan = scan

    def run(self):
        try:
            devices = lan.discover_merged() if self.scan else lan.neighbors()
        except Exception as error:  # noqa: BLE001 - affiché dans l'interface
            self.finished_read.emit([], str(error))
            return
        self.finished_read.emit(devices, "")


class DevicesTab(QWidget):
    def __init__(self, parent=None):
        super().__init__(parent)
        self.config = cfg.load_config()
        self._worker = None
        self._busy = False
        layout = QVBoxLayout(self)

        controls = QHBoxLayout()
        self.refresh_button = QPushButton("Actualiser")
        self.refresh_button.clicked.connect(self.refresh)
        self.scan_button = QPushButton("Sonder le réseau")
        self.scan_button.clicked.connect(self.scan)
        self.info = QLabel()
        self.info.setStyleSheet("color: palette(mid);")
        controls.addWidget(self.refresh_button)
        controls.addWidget(self.scan_button)
        controls.addWidget(self.info)
        controls.addStretch(1)
        layout.addLayout(controls)

        self.table = _table(["Nom", "Adresse IP", "MAC", "Interface", "État", "Rôle"])
        layout.addWidget(self.table, 1)

        self.hint = QLabel(
            "Source : table de voisinage du noyau, complétée par un balayage nmap du réseau local "
            "sans privilèges (bouton « Sonder le réseau »). Les appareils silencieux ou hors ligne n'apparaissent pas."
        )
        self.hint.setWordWrap(True)
        self.hint.setStyleSheet("color: palette(mid);")
        layout.addWidget(self.hint)

        self.timer = QTimer(self)
        self.timer.timeout.connect(self.refresh)
        interval = max(int(self.config.get("devices", {}).get("refresh_s", 30)), 5)
        self.timer.start(interval * 1000)
        self.refresh()

    def _set_busy(self, busy, message=""):
        self._busy = busy
        self.refresh_button.setEnabled(not busy)
        self.scan_button.setEnabled(not busy)
        if message:
            self.info.setText(message)

    def _start(self, scan):
        """Démarre une lecture ; un seul travail à la fois."""
        if self._busy:
            return
        self._set_busy(True, "Balayage du réseau local en cours…" if scan else "Chargement des appareils…")
        self._worker = DevicesWorker(scan, self)
        self._worker.finished_read.connect(self._done)
        self._worker.finished.connect(self._worker.deleteLater)
        self._worker.start()

    def refresh(self):
        self._start(scan=False)

    def scan(self):
        self._start(scan=True)

    def _done(self, devices, error):
        self._worker = None
        self._set_busy(False)
        if error:
            self.info.setText(f"Appareils indisponibles : {error}")
            return
        self._populate(devices)
        self.info.setText(f"{len(devices)} appareil(s) · actualisé à {now_iso()[11:16]}")

    def _populate(self, devices):
        self.table.setRowCount(len(devices))
        for row, device in enumerate(devices):
            values = [
                device["name"],
                device["ip"],
                device["mac"] or "—",
                device["interface"] or "—",
                device["state"],
                device["role"] or "—",
            ]
            for column, value in enumerate(values):
                self.table.setItem(row, column, QTableWidgetItem(value))


class MainWindow(QMainWindow):
    def __init__(self):
        super().__init__()
        self.setWindowTitle("GlassWire — Compagnon réseau")
        self.setWindowIcon(QIcon.fromTheme("network-wired"))
        self.resize(1000, 720)

        tabs = QTabWidget()
        tabs.addTab(AlertsTab(), "Alertes")
        tabs.addTab(HistoryTab(), "Historique")
        tabs.addTab(DevicesTab(), "Appareils")
        self.setCentralWidget(tabs)


def main(argv=None):
    app = QApplication(argv if argv is not None else sys.argv)
    app.setApplicationName("glasswire-companion")
    app.setApplicationDisplayName("GlassWire")
    app.setDesktopFileName("glasswire")
    window = MainWindow()
    window.show()
    return app.exec()


if __name__ == "__main__":
    raise SystemExit(main())
