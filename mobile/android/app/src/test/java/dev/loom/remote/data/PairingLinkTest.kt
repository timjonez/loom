package dev.loom.remote.data

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class PairingLinkTest {
    private val fp = "ab".repeat(32)

    @Test
    fun parsesTheDesktopsLink() {
        val link = PairingLink.parse("loom://pair?h=100.64.1.2&p=7520&fp=$fp&c=ABCD2345&n=My%20Laptop")
        assertEquals(PairingLink("100.64.1.2", 7520, fp, "ABCD2345", "My Laptop"), link)
    }

    @Test
    fun acceptsIpv6HostsAndUppercaseFingerprints() {
        val link = PairingLink.parse("loom://pair?h=fd7a%3A115c%3A%3A1&p=7520&fp=${fp.uppercase()}&c=abcd-2345&n=")
        assertEquals("fd7a:115c::1", link?.host)
        assertEquals(fp, link?.fingerprint)
        assertEquals("ABCD2345", link?.code)
        assertEquals("fd7a:115c::1", link?.name)
    }

    @Test
    fun rejectsIncompleteOrForeignLinks() {
        assertNull(PairingLink.parse("https://example.com"))
        assertNull(PairingLink.parse("loom://pair?h=1.2.3.4&p=7520&c=ABCD2345"))
        assertNull(PairingLink.parse("loom://pair?h=1.2.3.4&p=99999&fp=$fp&c=ABCD2345"))
        assertNull(PairingLink.parse("loom://pair?h=1.2.3.4&p=7520&fp=abc&c=ABCD2345"))
        assertNull(PairingLink.parse("loom://pair?h=1.2.3.4&p=7520&fp=$fp&c=ABC"))
    }

    @Test
    fun normalizesTypedCodes() {
        assertEquals("ABCD2345", PairingLink.normalizeCode(" abcd-2345 "))
    }

    @Test
    fun parsesTypedAddresses() {
        assertEquals("10.0.0.5" to 7520, PairingLink.parseAddress("10.0.0.5"))
        assertEquals("10.0.0.5" to 9000, PairingLink.parseAddress("10.0.0.5:9000"))
        assertEquals("laptop.tail1234.ts.net" to 7520, PairingLink.parseAddress("laptop.tail1234.ts.net:7520"))
        assertEquals("fd7a::1" to 7521, PairingLink.parseAddress("[fd7a::1]:7521"))
        assertEquals("fd7a::1" to 7520, PairingLink.parseAddress("fd7a::1"))
        assertNull(PairingLink.parseAddress(""))
        assertNull(PairingLink.parseAddress("host:notaport"))
        assertNull(PairingLink.parseAddress("[fd7a::1"))
    }

    @Test
    fun endpointBracketsIpv6() {
        assertEquals("[fd7a::1]:7520", Endpoint("fd7a::1", 7520, null).authority)
        assertEquals("10.0.0.5:7520", Endpoint("10.0.0.5", 7520, null).authority)
    }
}
