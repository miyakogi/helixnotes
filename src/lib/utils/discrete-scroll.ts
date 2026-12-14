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
