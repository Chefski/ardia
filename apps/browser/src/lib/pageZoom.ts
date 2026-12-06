export const DEFAULT_PAGE_ZOOM_STEPS: readonly number[] = [0.5, 0.67, 0.75, 0.8, 0.9, 1, 1.1, 1.25, 1.5, 1.75, 2];

export const validDefaultPageZoom = (value: unknown): value is number => typeof value === "number" && DEFAULT_PAGE_ZOOM_STEPS.includes(value);
