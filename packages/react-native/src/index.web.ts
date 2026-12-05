import type { WasmSource } from '@ubjs/wasm';
import { uniffiInitAsync as openWasmModule } from './generated/web';

export * from './generated/web/blerivo';
export { default } from './generated/web';

// Under Metro, pass the asset's URI: it does not resolve `new URL(..., import.meta.url)`.
export function uniffiInitAsync(
  source: WasmSource = new URL('./generated/web/blerivo.wasm', import.meta.url),
): Promise<void> {
  return openWasmModule(source);
}
