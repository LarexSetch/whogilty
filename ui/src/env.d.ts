/// <reference types="vite/client" />

interface ImportMetaEnv {
  readonly API_HOST?: string;
}

interface Window {
  __WHOGILTY_CONFIG__?: { API_HOST?: string };
}

declare module "cytoscape-elk" {
  const extension: (cytoscape: unknown) => void;
  export default extension;
}
