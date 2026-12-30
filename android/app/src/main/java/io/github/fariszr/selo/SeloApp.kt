package io.github.fariszr.selo

import android.app.Application
import android.content.Context

class SeloApp : Application() {
    val core: Core by lazy { Core(this) }

    override fun onCreate() {
        super.onCreate()
        if (BuildConfig.SENTRY_DSN.isNotEmpty()) CrashReports.install(this)
        Notifications.createChannels(this)
        Ringer.recover(this)
    }
}

val Context.seloCore: Core
    get() = (applicationContext as SeloApp).core
