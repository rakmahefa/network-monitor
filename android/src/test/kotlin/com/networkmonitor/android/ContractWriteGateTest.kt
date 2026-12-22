package com.networkmonitor.android

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ContractWriteGateTest {
    private fun gate(model: TrafficModel, lastRevision: Long, fileExists: Boolean = true) =
        ContractWriteGate.shouldWrite(fileExists, model.revision, lastRevision)

    @Test
    fun writesWhenTheContractFileIsMissing() {
        assertTrue(ContractWriteGate.shouldWrite(fileExists = false, revision = 0L, lastRevision = 0L))
    }

    @Test
    fun skipsAnUnchangedContract() {
        assertFalse(ContractWriteGate.shouldWrite(fileExists = true, revision = 7L, lastRevision = 7L))
    }

    @Test
    fun writesWhenTheModelRevisionMoved() {
        assertTrue(ContractWriteGate.shouldWrite(fileExists = true, revision = 8L, lastRevision = 7L))
    }

    @Test
    fun anEmptySampleDoesNotRewriteTraffic() {
        val model = TrafficModel()
        val revision = model.revision
        // Un échantillon sans octet nouveau (compteurs identiques) ne salit rien.
        model.add("Firefox", "Maison", "wlan0", 0L, 0L, 1_766_000_000_000L)
        assertEquals(revision, model.revision)
        assertFalse(gate(model, revision))
    }

    @Test
    fun newTrafficRewritesTheContract() {
        val model = TrafficModel()
        val revision = model.revision
        model.add("Firefox", "Maison", "wlan0", 1000L, 100L, 1_766_000_000_000L)
        assertTrue(model.revision > revision)
        assertTrue(gate(model, revision))
    }

    @Test
    fun pruningExpiredBucketsRewritesTheContract() {
        val model = TrafficModel()
        val old = listOf(TrafficFact("Vieux", "Maison", "wlan0", 10L, 5L))
        model.load(
            TrafficStore(
                hours = listOf(TrafficBucket("2020-01-01T10", old)),
                days = listOf(TrafficBucket("2020-01-01", old)),
            ),
        )
        val revision = model.revision
        model.prune("2026-12-20")
        assertTrue(model.revision > revision)
        assertTrue(gate(model, revision))
    }
}
