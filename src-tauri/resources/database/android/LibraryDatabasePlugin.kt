package com.gabriel.notia

import android.app.Activity
import android.net.Uri
import android.provider.DocumentsContract
import android.util.Log
import app.tauri.annotation.Command
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.io.File

/**
 * SQLite boundary for Android libraries.
 *
 * The database of each library lives for good in the app's private storage
 * (Rust decides the path, `database::mobile_database_path`) and Rust opens it
 * directly with WAL. Nothing copies it back to the library's folder.
 *
 * Libraries from before kept their database inside the folder
 * (`<library>/.notia/notia.db`, through SAF). `importDatabase` copies that
 * document once into the private path when the private database does not
 * exist yet; afterwards the folder's copy is left as it was.
 *
 * - The import writes a temporary file next to the target and renames it, so
 *   an interrupted import never leaves a truncated database in place.
 * - A folder without a database is not an error: Rust creates a new one (or,
 *   for a client's copy, builds it from the host).
 * - Revoked SAF grants surface as `ok:false` with an explicit message.
 * - Only files inside the app's private storage are written.
 *
 * Tauri delivers the commands on the main thread; their work runs on the
 * storage thread shared with the SAF plugin (`NotiaStorageThread`), so
 * copying a large database never freezes the interface.
 */
@TauriPlugin
class LibraryDatabasePlugin(private val activity: Activity) : Plugin(activity) {

    @Command
    fun importDatabase(invoke: Invoke) = onStorageThread { import(invoke) }

    private fun onStorageThread(work: () -> Unit) {
        NotiaStorageThread.work.execute { work() }
    }

    /**
     * Arguments read by hand: `parseArgs` cannot build Kotlin data classes
     * (Jackson has no Kotlin module here). The URI stays opaque.
     */
    private fun import(invoke: Invoke) {
        val libraryUri = invoke.getArgs().getString("libraryUri", null)
        if (libraryUri.isNullOrEmpty() || !libraryUri.startsWith("content://")) {
            invoke.resolve(failure("La biblioteca no tiene una carpeta Android válida."))
            return
        }
        val target = privateTarget(invoke.getArgs().getString("targetPath", null))
        if (target == null) {
            invoke.resolve(failure("La base SQLite tiene que quedar en el almacenamiento privado de Notia."))
            return
        }
        try {
            if (target.isFile) {
                invoke.resolve(success(imported = false))
                return
            }
            val source = libraryDatabase(libraryUri)
            if (source == null) {
                invoke.resolve(success(imported = false))
                return
            }
            target.parentFile?.mkdirs()
            val partial = File(target.parentFile, "${target.name}.importing")
            activity.contentResolver.openInputStream(source)?.use { input ->
                partial.outputStream().use { output -> input.copyTo(output) }
            } ?: error("No se pudo leer la base SQLite de la biblioteca.")
            if (!partial.renameTo(target)) {
                partial.delete()
                error("No se pudo guardar la base SQLite en el almacenamiento privado.")
            }
            invoke.resolve(success(imported = true))
        } catch (_: SecurityException) {
            invoke.resolve(failure("El permiso de la carpeta fue revocado. Volvé a seleccionar la biblioteca."))
        } catch (error: IllegalStateException) {
            invoke.resolve(failure(error.message ?: "No se pudo importar la base SQLite de la biblioteca."))
        } catch (error: Exception) {
            // Only the kind of failure: its message may carry the URI.
            Log.e(TAG, "import failed: ${error.javaClass.simpleName}")
            invoke.resolve(failure("No se pudo importar la base SQLite de la biblioteca."))
        }
    }

    /** `path` when it is a file inside the app's private storage. */
    private fun privateTarget(path: String?): File? {
        if (path.isNullOrEmpty()) return null
        val file = File(path).canonicalFile
        val privateRoot = File(activity.applicationInfo.dataDir).canonicalFile
        return if (file.path.startsWith(privateRoot.path + File.separator)) file else null
    }

    /**
     * The library's old database document, or `null` without one. A sync
     * interrupted by the former plugin may have left only `notia.db.backup`;
     * it is the database then.
     */
    private fun libraryDatabase(libraryUriValue: String): Uri? {
        val libraryUri = rootDocumentUri(Uri.parse(libraryUriValue))
        val notiaDirectory = findChild(libraryUri, NOTIA_DIRECTORY) ?: return null
        return findChild(notiaDirectory, DATABASE_FILE) ?: findChild(notiaDirectory, DATABASE_BACKUP_FILE)
    }

    /**
     * The document of the library's root. A library is kept as its tree URI
     * (`/tree/<id>`), which has no document id of its own: listing its
     * children needs the root document (`/tree/<id>/document/<id>`). A
     * document URI passes unchanged.
     */
    private fun rootDocumentUri(libraryUri: Uri): Uri {
        if (DocumentsContract.isDocumentUri(activity, libraryUri)) return libraryUri
        return DocumentsContract.buildDocumentUriUsingTree(libraryUri, DocumentsContract.getTreeDocumentId(libraryUri))
    }

    private fun findChild(parentUri: Uri, name: String): Uri? {
        val resolver = activity.contentResolver
        val children = DocumentsContract.buildChildDocumentsUriUsingTree(parentUri, DocumentsContract.getDocumentId(parentUri))
        resolver.query(children, arrayOf(DocumentsContract.Document.COLUMN_DOCUMENT_ID, DocumentsContract.Document.COLUMN_DISPLAY_NAME), null, null, null)?.use { cursor ->
            val id = cursor.getColumnIndexOrThrow(DocumentsContract.Document.COLUMN_DOCUMENT_ID)
            val displayName = cursor.getColumnIndexOrThrow(DocumentsContract.Document.COLUMN_DISPLAY_NAME)
            while (cursor.moveToNext()) if (cursor.getString(displayName) == name) {
                return DocumentsContract.buildDocumentUriUsingTree(parentUri, cursor.getString(id))
            }
        }
        return null
    }

    private fun success(imported: Boolean) = JSObject().put("ok", true).put("imported", imported)
    private fun failure(message: String) = JSObject().put("ok", false).put("error", message)

    private companion object {
        const val TAG = "NotiaDatabase"
        const val NOTIA_DIRECTORY = ".notia"
        const val DATABASE_FILE = "notia.db"
        const val DATABASE_BACKUP_FILE = "notia.db.backup"
    }
}
