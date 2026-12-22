package dev.loom.remote.data

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class ProfilesTest {
    private fun computer(id: String, host: String = "$id.tail", fp: String = "fp-$id", name: String = id) =
        ServerConfig(host = host, port = 7520, fingerprint = fp, token = "t-$id", deviceId = id, serverName = name)

    private val desk = computer("desk")
    private val laptop = computer("laptop")

    @Test
    fun addingAComputerMakesItCurrent() {
        val p = Profiles().added(desk).added(laptop)
        assertEquals(listOf(desk, laptop), p.computers)
        assertEquals(laptop, p.current)
    }

    @Test
    fun pairingTheSameComputerAgainReplacesItInPlace() {
        val again = computer("desk-2", host = desk.host, fp = "new-cert")
        val p = Profiles().added(desk).added(laptop).added(again)
        assertEquals(listOf(again, laptop), p.computers)
        assertEquals(again, p.current)
    }

    @Test
    fun aMatchingCertificateAtANewAddressIsTheSameComputer() {
        val moved = computer("desk-2", host = "192.168.1.20", fp = desk.fingerprint.uppercase())
        assertEquals(listOf(moved), Profiles().added(desk).added(moved).computers)
    }

    @Test
    fun switchingOnlyGoesToKnownComputers() {
        val p = Profiles().added(desk).added(laptop)
        assertEquals(desk, p.switchedTo("desk").current)
        assertEquals(laptop, p.switchedTo("nope").current)
    }

    @Test
    fun removingTheCurrentComputerFallsBackToTheFirstLeft() {
        val p = Profiles().added(desk).added(laptop).removed("laptop")
        assertEquals(desk, p.current)
        assertEquals("desk", p.currentId)
    }

    @Test
    fun removingAnotherComputerKeepsTheCurrentOne() {
        val p = Profiles().added(desk).added(laptop).removed("desk")
        assertEquals(laptop, p.current)
    }

    @Test
    fun removingTheLastComputerLeavesNone() {
        val p = Profiles().added(desk).removed("desk")
        assertNull(p.current)
        assertNull(p.currentId)
    }

    @Test
    fun roundTrips() {
        val p = Profiles().added(desk).added(laptop).switchedTo("desk")
        assertEquals(p, Profiles.decode(Profiles.encode(p)))
        assertEquals(Profiles(), Profiles.decode(Profiles.encode(Profiles())))
    }

    @Test
    fun readsTheSinglePairingSavedBeforeProfiles() {
        val legacy = LoomJson.encodeToString(ServerConfig.serializer(), desk)
        assertEquals(Profiles(listOf(desk), "desk"), Profiles.decode(legacy))
    }

    @Test
    fun unreadableDataIsNull() {
        assertNull(Profiles.decode("not json"))
    }
}
