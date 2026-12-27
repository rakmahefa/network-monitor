package com.networkmonitor.android

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class CounterBaselineTest {
    private val wifi = "wlan0"
    private val vpn = "tun0"

    @Test
    fun firstSampleNeverResets() {
        val decision = CounterBaseline.decide(null, mapOf(wifi to Pair(100L, 50L)))
        assertEquals(CounterBaseline.NONE, decision)
        assertFalse(decision.reset)
        assertFalse(decision.adjust)
    }

    @Test
    fun growingCountersKeepTheSameBaseline() {
        val decision = CounterBaseline.decide(
            mapOf(wifi to Pair(100L, 50L)),
            mapOf(wifi to Pair(900L, 400L)),
        )
        assertFalse(decision.reset)
        assertFalse(decision.adjust)
    }

    @Test
    fun removedInterfaceIsNotAResetAndLeavesTheBaselineExact() {
        val previous = mapOf(wifi to Pair(1000L, 200L), vpn to Pair(400L, 100L))
        val current = mapOf(wifi to Pair(1500L, 300L))
        val decision = CounterBaseline.decide(previous, current)
        assertFalse(decision.reset)
        assertTrue(decision.adjust)
        assertEquals(400L, decision.removedRx)
        assertEquals(100L, decision.removedTx)
        assertEquals(0L, decision.addedRx)
        assertEquals(0L, decision.addedTx)
        // Total depuis minuit inchangé : (1500 - (1000 - 400)) = 900 = 1000 - 100.
        val baseRx = 1000L
        assertEquals(900L, current.getValue(wifi).first - (baseRx - decision.removedRx))
    }

    @Test
    fun trafficStatsFallbackSwitchIsAnAdjustment() {
        val deviceTotal = 5000L
        val previous = mapOf(wifi to Pair(1000L, 200L), vpn to Pair(400L, 100L))
        val fallback = mapOf("rmnet_data0" to Pair(deviceTotal, deviceTotal))
        val decision = CounterBaseline.decide(previous, fallback)
        assertFalse(decision.reset)
        assertEquals(1400L, decision.removedRx)
        assertEquals(300L, decision.removedTx)
        assertEquals(deviceTotal, decision.addedRx)
        assertEquals(deviceTotal, decision.addedTx)
    }

    @Test
    fun countersBackToZeroOnTheSameSetIsAReset() {
        val decision = CounterBaseline.decide(
            mapOf(wifi to Pair(1000L, 200L)),
            mapOf(wifi to Pair(10L, 0L)),
        )
        assertTrue(decision.reset)
        assertFalse(decision.adjust)
    }

    @Test
    fun counterRegressionDeltaCountsBytesSinceReset() {
        val deltas = CounterBaseline.deltas(
            mapOf("ap0" to Pair(1000L, 200L), "wlan0" to Pair(500L, 100L)),
            mapOf("ap0" to Pair(40L, 7L), "wlan0" to Pair(600L, 150L)),
        )
        assertEquals(Pair(40L, 7L), deltas["ap0"])
        assertEquals(Pair(100L, 50L), deltas["wlan0"])
    }

    @Test
    fun newlyAppearedInterfaceHasNoDeltaOnFirstSample() {
        val deltas = CounterBaseline.deltas(
            mapOf("wlan0" to Pair(500L, 100L)),
            mapOf("wlan0" to Pair(600L, 120L), "ap0" to Pair(40L, 7L)),
        )
        assertEquals(setOf("wlan0"), deltas.keys)
        assertEquals(Pair(100L, 20L), deltas["wlan0"])
        assertTrue(CounterBaseline.deltas(null, mapOf("wlan0" to Pair(1L, 1L))).isEmpty())
    }

    @Test
    fun rebootedCountersBelowThePersistedBaseAreRebased() {
        // Base persistée avant redémarrage : 5 Gio lus, compteurs post-boot à 0.
        assertTrue(CounterBaseline.rebased(Pair(0L, 0L), Pair(5_368_709_120L, 12_345L)))
        // Une seule direction peut reculer (interface recréée plus tard).
        assertTrue(CounterBaseline.rebased(Pair(5_368_709_120L, 0L), Pair(5_368_709_120L, 9_000L)))
    }

    @Test
    fun restoredBaseAboveCurrentCountersIsARealRegression() {
        // Base restaurée depuis app-totals.json, puis compteurs repartis de zéro.
        val base = Pair(1_073_741_824L, 2_147_483_648L)
        val device = Pair(4_194_304L, 1_048_576L)
        assertTrue(CounterBaseline.rebased(device, base))
        // Les compteurs dépassent la base : aucun recalage.
        assertFalse(CounterBaseline.rebased(Pair(base.first + 1L, base.second), base))
    }

    @Test
    fun equalCountersAndMissingBaseAreNotRebased() {
        assertFalse(CounterBaseline.rebased(Pair(1_000L, 500L), Pair(1_000L, 500L)))
        assertFalse(CounterBaseline.rebased(Pair(0L, 0L), Pair(-1L, -1L)))
        assertFalse(CounterBaseline.rebased(Pair(0L, 0L), Pair(0L, -1L)))
    }

    @Test
    fun zeroCountersOnTheSameSetDoNotReset() {
        val decision = CounterBaseline.decide(
            mapOf(wifi to Pair(0L, 0L)),
            mapOf(wifi to Pair(0L, 0L)),
        )
        assertFalse(decision.reset)
        assertFalse(decision.adjust)
    }
}
