package io.github.fariszr.selo

import android.content.Context

object Native {
    init {
        System.loadLibrary("selo_ffi")
    }

    external fun init(context: Context)
}
