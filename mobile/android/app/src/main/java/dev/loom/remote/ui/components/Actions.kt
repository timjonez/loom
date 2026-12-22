package dev.loom.remote.ui.components

import androidx.compose.material3.SnackbarHostState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import dev.loom.remote.data.RemoteException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch

/** Runs calls to Loom, tracks whether one is in flight, and reports failures in a snackbar. */
class ActionRunner(private val scope: CoroutineScope, private val snackbar: SnackbarHostState) {
    var busy by mutableStateOf(false)
        private set

    fun run(success: String? = null, block: suspend () -> Unit) {
        if (busy) return
        busy = true
        scope.launch {
            try {
                block()
                success?.let { snackbar.showSnackbar(it) }
            } catch (e: RemoteException) {
                snackbar.showSnackbar(e.message ?: "Something went wrong")
            } finally {
                busy = false
            }
        }
    }
}

@Composable
fun rememberActionRunner(snackbar: SnackbarHostState): ActionRunner {
    val scope = rememberCoroutineScope()
    return remember(scope, snackbar) { ActionRunner(scope, snackbar) }
}
