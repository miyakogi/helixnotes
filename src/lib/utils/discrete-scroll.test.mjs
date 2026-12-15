import assert from 'node:assert/strict';
import test from 'node:test';

const {
	DISCRETE_WHEEL_STEP_PX,
	normalizeWheelDeltaPx,
	DiscreteWheelAccumulator,
	isTouchpadWheelDelta,
	isHorizontalWheelGesture,
	TouchpadWheelAccumulator,
	findWheelScroller,
} = await import(new URL('./discrete-scroll.ts', import.meta.url));

test('uses a 50px discrete step', () => {
	assert.equal(DISCRETE_WHEEL_STEP_PX, 50);
});

test('normalizes pixel, line and page wheel deltas to pixels', () => {
	assert.equal(normalizeWheelDeltaPx(100, 0, 800), 100);
	assert.equal(normalizeWheelDeltaPx(3, 1, 800), 102);
	assert.equal(normalizeWheelDeltaPx(1, 2, 800), 800);
	assert.equal(normalizeWheelDeltaPx(-3, 1, 800), -102);
});

test('classifies small pixel deltas as touchpad input', () => {
	assert.equal(isTouchpadWheelDelta(12, 0), true);
	assert.equal(isTouchpadWheelDelta(-49, 0), true);
	assert.equal(isTouchpadWheelDelta(50, 0), false);
	assert.equal(isTouchpadWheelDelta(100, 0), false);
	assert.equal(isTouchpadWheelDelta(3, 1), false);
	assert.equal(isTouchpadWheelDelta(1, 2), false);
});

test('horizontal-dominant gestures are left to native horizontal scrolling', () => {
	assert.equal(isHorizontalWheelGesture(30, 1), true);
	assert.equal(isHorizontalWheelGesture(-30, -1), true);
	assert.equal(isHorizontalWheelGesture(30, 0), true);
	assert.equal(isHorizontalWheelGesture(0, 100), false);
	assert.equal(isHorizontalWheelGesture(10, 10), false);
	assert.equal(isHorizontalWheelGesture(0, 0), false);
});

test('touchpad accumulator returns the exact accumulated delta on flush', () => {
	const scroller = new TouchpadWheelAccumulator();
	scroller.add(12);
	scroller.add(8);
	assert.equal(scroller.pending, 20);
	assert.equal(scroller.take(), 20);
	assert.equal(scroller.take(), 0);
	scroller.add(-15);
	assert.equal(scroller.take(), -15);
});

test('accumulates small deltas until a full 50px step is reached', () => {
	const scroller = new DiscreteWheelAccumulator();
	assert.equal(scroller.feed(40, 0), 0);
	assert.equal(scroller.feed(40, 50), 50);
	assert.equal(scroller.feed(40, 100), 50);
	assert.equal(scroller.feed(-40, 150), 0);
});

test('drops the remainder after an idle gap', () => {
	const scroller = new DiscreteWheelAccumulator();
	assert.equal(scroller.feed(30, 0), 0);
	assert.equal(scroller.feed(30, 1000), 0);
	assert.equal(scroller.feed(30, 1050), 50);
});

const scroller = (overrides = {}) => ({
	overflowY: 'auto',
	scrollHeight: 1000,
	clientHeight: 200,
	scrollTop: 0,
	...overrides,
});

test('wheel scroller search ignores horizontal-only input', () => {
	assert.equal(findWheelScroller([scroller()], 0), null);
});

test('wheel scroller search picks the innermost movable ancestor', () => {
	const inner = scroller({ scrollTop: 100 });
	const outer = scroller();
	assert.equal(findWheelScroller([inner, outer], 40), inner);
	assert.equal(findWheelScroller([inner, outer], -40), inner);
});

test('wheel scroller search chains past a scroller at its limit', () => {
	const atBottom = scroller({ scrollTop: 800 });
	const outer = scroller({ scrollTop: 100 });
	assert.equal(findWheelScroller([atBottom, outer], 40), outer);
	const atTop = scroller({ scrollTop: 0 });
	assert.equal(findWheelScroller([atTop, outer], -40), outer);
	assert.equal(findWheelScroller([atBottom, scroller({ scrollHeight: 200, clientHeight: 200 })], 40), null);
});

test('wheel scroller search skips non-scrollable and non-overflowing ancestors', () => {
	const visible = scroller({ overflowY: 'visible', scrollTop: 100 });
	const fits = scroller({ scrollHeight: 200, clientHeight: 200, scrollTop: 0 });
	const outer = scroller({ scrollTop: 100 });
	assert.equal(findWheelScroller([visible, fits, outer], 40), outer);
});

test('applies whole steps for mouse notches in both directions', () => {
	const scroller = new DiscreteWheelAccumulator();
	assert.equal(scroller.feed(100, 0), 100);
	assert.equal(scroller.feed(-100, 50), -100);
	assert.equal(scroller.feed(250, 100), 250);
});
