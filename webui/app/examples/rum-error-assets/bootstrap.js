import init, * as bridge from './bridge.js';
await init();
bridge.initialize();
window.__rust_bridge = bridge;
