package io.github.topolinocamperino.piri

import android.content.Context
import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import org.json.JSONArray
import org.json.JSONObject
import java.net.Inet4Address
import java.net.InetAddress

/** Un PC dell'account. [id] è vuoto finché nessun PC lo ha detto (PIRI fino alla 0.4). */
data class Pc(val id: String, val name: String, val ip: String, val online: Boolean = false, val alive: Boolean = false) {
    val key get() = id.ifEmpty { ip }
}

object Tailnet {
    const val APP = "com.tailscale.ipn"

    enum class State { READY, NOT_INSTALLED, NOT_CONNECTED }

    /** 100.64.0.0/10 e fd7a:115c:a1e0::/48. */
    fun owns(a: InetAddress): Boolean {
        val b = a.address.map { it.toInt() and 0xff }
        return if (a is Inet4Address) b[0] == 100 && b[1] in 64..127
        else b.take(6) == listOf(0xfd, 0x7a, 0x11, 0x5c, 0xa1, 0xe0)
    }

    /**
     * Gli stessi indirizzi li usano anche alcuni operatori mobili: senza Tailscale acceso non ci si
     * collega a nessuno. Le versioni di prova saltano il controllo, come `dev` sui PC.
     */
    @Suppress("DEPRECATION")
    fun state(context: Context): State {
        if (BuildConfig.DEBUG) return State.READY
        val cm = context.getSystemService(ConnectivityManager::class.java)
        val on = cm.allNetworks.any { n ->
            cm.getNetworkCapabilities(n)?.hasTransport(NetworkCapabilities.TRANSPORT_VPN) == true &&
                cm.getLinkProperties(n)?.linkAddresses.orEmpty().any { owns(it.address) }
        }
        return when {
            on -> State.READY
            context.packageManager.getLaunchIntentForPackage(APP) == null -> State.NOT_INSTALLED
            else -> State.NOT_CONNECTED
        }
    }

    /** L'indirizzo Tailscale di un nome o di un IP. Va chiamata fuori dal thread dell'interfaccia. */
    fun resolve(host: String): InetAddress? = runCatching {
        val all = InetAddress.getAllByName(host).filter { BuildConfig.DEBUG || owns(it) }
        // I PC riconoscono i propri dispositivi dall'indirizzo IPv4.
        all.firstOrNull { it is Inet4Address } ?: all.firstOrNull()
    }.getOrNull()

    fun watch(context: Context, changed: () -> Unit): () -> Unit {
        val cm = context.getSystemService(ConnectivityManager::class.java)
        val callback = object : ConnectivityManager.NetworkCallback() {
            override fun onLinkPropertiesChanged(network: Network, link: LinkProperties) = changed()
            override fun onLost(network: Network) = changed()
        }
        val vpn = NetworkRequest.Builder()
            .addTransportType(NetworkCapabilities.TRANSPORT_VPN)
            .removeCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN)
            .build()
        cm.registerNetworkCallback(vpn, callback)
        return { cm.unregisterNetworkCallback(callback) }
    }
}

/** I PC conosciuti. Un'app Android non può leggerli da Tailscale: li dice uno qualsiasi dei PC. */
object Pcs {
    /** Che cosa risponde un indirizzo: `list` manca se il suo PIRI è precedente alla 0.5. */
    class Reply(val alive: Boolean, val list: List<Pc>?)

    fun ask(ip: InetAddress): Reply = runCatching {
        Link.side(ip, Protocol.DEVICES, connect = 4000, read = 6000) { _, input, answer ->
            val list = if (answer == Answer.ACCEPTED) (Down.read(input) as? Down.Devices)?.let { parse(it.json) } else null
            Reply(true, list)
        }
    }.getOrElse { Reply(false, null) }

    fun parse(json: String): List<Pc> {
        val all = JSONArray(json)
        return (0 until all.length()).map(all::getJSONObject).map {
            Pc(it.optString("id"), it.getString("name"), it.getString("ip"), it.optBoolean("online"))
        }
    }

    fun json(list: List<Pc>): String = JSONArray(
        list.map { JSONObject(mapOf("id" to it.id, "name" to it.name, "ip" to it.ip, "online" to it.online)) },
    ).toString()

    /** Unisce ciò che si sapeva con le risposte, una per indirizzo interrogato. */
    fun merge(known: List<Pc>, replies: Map<String, Reply>): List<Pc> {
        val told = replies.values.mapNotNull { it.list }.flatten().groupBy { it.id }
            .map { (_, same) -> same.first().copy(online = same.any { it.online }) }
        val silent = known.filter { k ->
            // Un PC sparito dall'account sparisce anche da qui.
            told.none { it.id == k.id || it.ip == k.ip } && (k.id.isEmpty() || told.isEmpty())
        }
        return (told + silent)
            .map { p ->
                val alive = replies[p.ip]?.alive == true
                p.copy(alive = alive, online = alive || (p.online && told.isNotEmpty()))
            }
            .sortedWith(compareBy({ !it.alive }, { !it.online }, { it.name.lowercase() }))
    }
}
