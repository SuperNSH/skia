import type { WebSurface } from "./load";

export const surfaces = new Map<number, WebSurface>();

let allocated = 0;

export const webHost = {
  allocate: (): number => ++allocated,
  release: (id: number): void => {
    surfaces.get(id)?.dispose();
    surfaces.delete(id);
  },
  hasGpuView: (): boolean => true,
  setDeviceIndependentFonts: (_id: number, _on: boolean): void => {},
};
