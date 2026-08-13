// Vitest global setup.
// DirectoryPicker reads window.__TAURI_INTERNALS__ at module-evaluation time
// to decide between the native OS picker and the in-app browser, so the stub
// must exist before any component module is imported.
import { vi } from 'vitest'

vi.stubGlobal('__TAURI_INTERNALS__', { invoke: vi.fn() })
