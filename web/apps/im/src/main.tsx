import React from 'react';
import ReactDOM from 'react-dom/client';
import App from './App';
import { createStandaloneBrowserCallCipher } from './sdk/browserStandaloneCallCipher';
import './styles.css';
import '@astryxdesign/core/reset.css';
import '@astryxdesign/core/astryx.css';
import '@astryxdesign/theme-neutral/theme.css';
import './chat/workspace.css';

ReactDOM.createRoot(document.getElementById('root')!).render(
  <React.StrictMode>
    <App callCipher={createStandaloneBrowserCallCipher} />
  </React.StrictMode>,
);
