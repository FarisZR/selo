package com.fariszr.selo

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Test

class HardwareMarkTest {
    @Test
    fun staysTheSameForOnePhoneOnly() {
        // printf 'selo-hardware-mark-v1\0%s' 0123456789abcdef | sha256sum
        assertEquals("1f8a2f129489027fd6420ad6aec61014d36accc4ec11724f395426950f77507b", hardwareMark("0123456789abcdef"))
        assertNotEquals(hardwareMark("0123456789abcdef"), hardwareMark("0123456789abcdee"))
    }

    @Test
    fun noIdMeansNoMark() {
        assertNull(hardwareMark(null as String?))
        assertNull(hardwareMark(""))
    }
}
