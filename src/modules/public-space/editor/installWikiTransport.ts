/* The editor's modules read the backend transport as they load: this one is
 * imported first, so they find the wiki's. */
import { installBackendTransport } from '../../../services/transport'
import { wikiOwnerTransport } from '../services/wikiOwnerTransport'

installBackendTransport(wikiOwnerTransport)
