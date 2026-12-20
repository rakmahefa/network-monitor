"""Fil d'écriture unique : sort les écritures disque des fils critiques.

Les fils d'échantillonnage (budget 1 s) et principal (cadence 2 s) publient un
instantané déjà construit ; la sérialisation et le `fsync` de
`contract.atomic_write` ont lieu dans un seul fil dédié, dans l'ordre d'arrivée.
"""

import queue
import threading


class Writer:
    """Exécute les écritures soumises dans un fil unique, en FIFO."""

    def __init__(self, name="state-writer"):
        self._queue = queue.SimpleQueue()
        self._thread = threading.Thread(target=self._run, name=name, daemon=True)
        self._thread.start()

    def submit(self, write):
        """Met une fonction d'écriture en file ; elle s'exécute dans le fil."""
        self._queue.put(write)

    def _run(self):
        while True:
            write = self._queue.get()
            if write is None:
                return
            try:
                write()
            except OSError:
                # Une écriture de mesure qui échoue ne doit pas arrêter le fil ;
                # le prochain instantané réessaiera.
                pass

    def close(self):
        """Vide la file, arrête le fil et attend la fin des écritures en cours."""
        self._queue.put(None)
        self._thread.join()
