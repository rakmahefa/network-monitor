package com.networkmonitor.android

import org.junit.Assert.assertEquals
import org.junit.Test

class PermissionsTest {
    @Test
    fun notificationRequestMessagesCoverApiAndOutcome() {
        assertEquals(
            "permission de notification non requise avant Android 13",
            Permissions.notificationRequestMessage(32, true, false),
        )
        assertEquals(
            "permission de notification déjà accordée",
            Permissions.notificationRequestMessage(33, true, true),
        )
        assertEquals(
            "demande de permission de notification envoyée",
            Permissions.notificationRequestMessage(33, false, true),
        )
        assertEquals(
            "activité indisponible",
            Permissions.notificationRequestMessage(34, false, false),
        )
    }
}
