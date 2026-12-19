/// <reference types="vite/client" />

declare module "cytoscape-elk" {
  const extension: (cytoscape: unknown) => void;
  export default extension;
}
