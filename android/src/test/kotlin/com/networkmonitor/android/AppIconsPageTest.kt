package com.networkmonitor.android

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class AppIconsPageTest {
    @Test
    fun pagesThatListAppsKeepIcons() {
        // Miroir de `data::tests::only_the_pages_that_list_apps_keep_icons` :
        // une page vide (démarrage) ou inconnue garde les icônes.
        for (page in listOf("apercu", "applications", "")) {
            assertTrue("page $page", pageShowsAppIcons(page))
        }
        for (page in listOf("appareils", "historique", "alertes", "reglages", "diagnostics")) {
            assertFalse("page $page", pageShowsAppIcons(page))
        }
    }
}
