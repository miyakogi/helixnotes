// Fixed-step wheel scrolling as an alternative to compositor pixel scrolling.
// Mouse-wheel notches apply in 50px steps (about two editor lines). Small
// pixel-mode deltas (touchpads) bypass the step grid and are flushed exactly
// by the caller on a 50ms timer, which keeps touchpad motion smoother.
export const DISCRETE_WHEEL_STEP_PX = 50;

const LINE_PX = 34;

export function normalizeWheelDeltaPx(deltaY: number, deltaMode: number, clientHeight: number): number {
	if (deltaMode === 1) return deltaY * LINE_PX;
	if (deltaMode === 2) return deltaY * clientHeight;
	return deltaY;
}

export function isTouchpadWheelDelta(deltaY: number, deltaMode: number): boolean {
	return deltaMode === 0 && Math.abs(deltaY) < DISCRETE_WHEEL_STEP_PX;
}

/** Horizontal-dominant gestures stay native so sideways scrolling is not swallowed. */
export function isHorizontalWheelGesture(deltaX: number, deltaY: number): boolean {
	return Math.abs(deltaX) > Math.abs(deltaY);
}

export class TouchpadWheelAccumulator {
	#pending = 0;

	add(deltaPx: number): void {
		this.#pending += deltaPx;
	}

	get pending(): number {
		return this.#pending;
	}

	take(): number {
		const pending = this.#pending;
		this.#pending = 0;
		return pending;
	}
}

export interface WheelScrollerCandidate {
	overflowY: string;
	scrollHeight: number;
	clientHeight: number;
	scrollTop: number;
}

/**
 * Pick the innermost ancestor that can actually scroll in the wheel direction.
 * Horizontal-only input (deltaY 0) and scrollers already at their limit are
 * skipped so native horizontal scrolling and nested-scroll chaining survive.
 */
export function findWheelScroller<T extends WheelScrollerCandidate>(
	candidates: readonly T[],
	deltaY: number,
): T | null {
	if (deltaY === 0) return null;
	for (const candidate of candidates) {
		if (candidate.overflowY !== 'auto' && candidate.overflowY !== 'scroll') continue;
		const maxScrollTop = candidate.scrollHeight - candidate.clientHeight;
		if (maxScrollTop <= 1) continue;
		if (deltaY > 0 && candidate.scrollTop >= maxScrollTop - 1) continue;
		if (deltaY < 0 && candidate.scrollTop <= 1) continue;
		return candidate;
	}
	return null;
}

export class DiscreteWheelAccumulator {
	#remainder = 0;
	#lastAt: number | null = null;

	feed(deltaPx: number, now = Date.now()): number {
		if (this.#lastAt !== null && now - this.#lastAt > 200) this.#remainder = 0;
		this.#lastAt = now;
		this.#remainder += deltaPx;
		const steps = Math.trunc(this.#remainder / DISCRETE_WHEEL_STEP_PX);
		this.#remainder -= steps * DISCRETE_WHEEL_STEP_PX;
		return steps === 0 ? 0 : steps * DISCRETE_WHEEL_STEP_PX;
	}

	reset(): void {
		this.#remainder = 0;
		this.#lastAt = null;
	}
}
