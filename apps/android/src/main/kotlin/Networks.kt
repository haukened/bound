package us.hauken.bound

import android.content.Context
import android.net.ConnectivityManager
import android.net.ConnectivityManager.NetworkCallback
import android.net.LinkProperties
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import us.hauken.bound.android.Cellular

/** What kind of network the phone has, for as long as Bound runs. */
class Networks(context: Context) {
    private val android = context.getSystemService(ConnectivityManager::class.java)

    /** Whether the owner pays for the network that's used now, as Android sees it. */
    val isMetered get() = android.isActiveNetworkMetered

    /** Which networks are cellular. It stays current. */
    val cellular = Cellular().also { all ->
        val names = mutableMapOf<Network, String>()
        val request = NetworkRequest.Builder().addTransportType(NetworkCapabilities.TRANSPORT_CELLULAR).build()
        android.registerNetworkCallback(request, object : NetworkCallback() {
            // Both come on the same thread.
            override fun onLinkPropertiesChanged(network: Network, now: LinkProperties) {
                now.interfaceName?.let { names[network] = it } ?: names.remove(network)
                all.set(names.values.toList())
            }
            override fun onLost(network: Network) {
                names.remove(network)
                all.set(names.values.toList())
            }
        })
    }

    /** Says whether it's metered now, and from then on each time that it changes. */
    fun watch(metered: (Boolean) -> Unit) = android.registerDefaultNetworkCallback(object : NetworkCallback() {
        private var last: Boolean? = null
        override fun onCapabilitiesChanged(network: Network, now: NetworkCapabilities) {
            val isMetered = !now.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED)
            if (isMetered != last) metered(isMetered)
            last = isMetered
        }
    })
}
