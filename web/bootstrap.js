// Only bootstrap code: UI, state, input handling and RPC are compiled from Rust.
import init from './arke_client.js';
try {
  await init();
  document.getElementById('loading')?.remove();
} catch (error) {
  document.getElementById('loading').textContent = `Arkeを起動できませんでした: ${error}`;
  console.error(error);
}
