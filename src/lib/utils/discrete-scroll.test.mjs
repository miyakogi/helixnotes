import assert from 'node:assert/strict';
import test from 'node:test';

const {
	DISCRETE_WHEEL_STEP_PX,
	normalizeWheelDeltaPx,
	DiscreteWheelAccumulator,
	isTouchpadWheelDelta,
	TouchpadWheelAccumulator,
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

test('applies whole steps for mouse notches in both directions', () => {
	const scroller = new DiscreteWheelAccumulator();
	assert.equal(scroller.feed(100, 0), 100);
	assert.equal(scroller.feed(-100, 50), -100);
	assert.equal(scroller.feed(250, 100), 250);
});
