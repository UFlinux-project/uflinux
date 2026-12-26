// SPDX-License-Identifier: GPL-3.0-only
#pragma once
#include <stdint.h>

// Values match the Settings frame-scheduler preference.
typedef enum { UF_ADAPTIVE, UF_MUTTER, UF_IMMEDIATE } UfScheduler;
extern UfScheduler uf_scheduler;
struct _ClutterFrameClock;
void uf_frame_clock_apply_scheduler(struct _ClutterFrameClock *clock);

// One per Clutter clock. Recovery expires on demand, without an idle timer.
typedef struct {
    int64_t until, last_feedback, last_miss, late;
    unsigned level;
} UfRecovery;

static inline void
uf_feedback(UfRecovery *state, int64_t period, int64_t target, int64_t actual,
            int64_t lateness)
{
    static const int64_t recovery_us[] = {66667, 266667, 1000000};
    const int64_t timeout = 2000000;
    if (period <= 0 || target <= 0 || actual <= state->last_feedback || actual < target - period / 2)
        return;
    if (state->level && actual - state->last_miss >= timeout)
        *state = (UfRecovery){0};
    state->last_feedback = actual;
    if (actual - target >= period / 2) {
        state->until = actual + recovery_us[state->level];
        state->late = state->level && lateness > 0 ? lateness : 0;
        state->last_miss = actual;
        if (state->level < 2)
            state->level++;
    }
}

static inline int64_t
uf_recovery_left(const UfRecovery *state, int64_t now)
{
    return now < state->until ? state->until - now : 0;
}

// Only advance dispatch by the missing part of the safety margin. Mutter's
// dynamic estimate already accounts for render work and some wakeup jitter.
static inline int64_t
uf_dispatch(const UfRecovery *state, int64_t now, int64_t wake,
            int64_t target, int64_t period, int64_t margin, int64_t base)
{
    if (wake <= now || target <= now)
        return now;
    if (period <= 0)
        return wake;
    int64_t floor = period / 10;
    if (floor > 1650) floor = 1650;
    if (floor < 800) floor = 800;
    if (floor > period / 4) floor = period / 4;
    if (uf_recovery_left(state, now)) {
        floor = period / 4;
        if (floor > 4167) floor = 4167;
        if (period <= 8333 && state->late) {
            int64_t extra = state->late;
            if (extra > 250) extra = 250;
            if (extra > period / 16) extra = period / 16;
            if (base + extra > floor) floor = base + extra;
        }
    }
    if (floor > margin)
        wake -= floor - margin;
    return wake < now ? now : wake;
}
