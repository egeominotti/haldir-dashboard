/** Logarithmic axis for pauses between events, with the limits Haldir classifies on. */
import { HOUR, MINUTE, SECOND } from './format';

const LOW = 20;
const HIGH = 2 * HOUR;
/** Position from 0 to 1. Pauses outside the axis sit on its ends. */
export const gapPosition = (ms: number) =>
  Math.log(Math.min(HIGH, Math.max(LOW, ms)) / LOW) / Math.log(HIGH / LOW);

export const GAP_TICKS: [number, string][] = [
  [100, '0.1s'], [SECOND, '1s'], [10 * SECOND, '10s'], [MINUTE, '1m'], [10 * MINUTE, '10m'], [HOUR, '1h'],
];
/** Haldir's default `classifier` values. */
export const SCANNER_MAX = 150;
export const AI_PAUSE_MIN = 1500;
