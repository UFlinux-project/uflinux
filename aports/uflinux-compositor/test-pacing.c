// SPDX-License-Identifier: GPL-3.0-only
#include "pacing.h"
#include <assert.h>

static int64_t advance(UfRecovery state, int64_t now, int period, int margin)
{
    return now + 10000 - uf_dispatch(&state, now, now+10000, now+20000,
                                     period, margin, 1000);
}

int main(void)
{
    UfRecovery invalid = {0};
    uf_feedback(&invalid, 10000, 20000, 0, 0);
    uf_feedback(&invalid, 10000, 20000, 14000, 0);
    uf_feedback(&invalid, 0, 10000, 20000, 0);
    assert(!invalid.last_feedback && !invalid.level);
    assert(uf_dispatch(&invalid, 10000, 16000, 20000, 10000, 500, 1000) == 15500);
    assert(uf_dispatch(&invalid, 15999, 16000, 20000, 10000, 500, 1000) == 15999);

    const int rates[] = {30, 60, 75, 90, 120, 144, 165, 240, 360};
    const int steady[] = {650, 650, 333, 111, 0, 0, 0, 0, 0};
    const int single[] = {3167, 3166, 2333, 1777, 1083, 736, 515, 41, 0};
    const int repeat[] = {3167, 3166, 2333, 1777, 1083, 736, 515, 250, 173};
    for (unsigned i = 0; i < sizeof rates / sizeof *rates; i++) {
        int p = (1000000 + rates[i]/2) / rates[i];
        UfRecovery s = {0}, other = {0};
        int64_t t = 100000;
        assert(advance(s,t,p,1000) == steady[i]);
        uf_feedback(&s,p,t-p,t,400);
        assert(advance(s,t,p,1000) == single[i] && s.until == t + 66667);
        assert(advance(other,t,p,1000) == steady[i]);
        assert(advance(s,s.until,p,1000) == steady[i]);
        t += 2*p;
        uf_feedback(&s,p,t-p,t,400);
        assert(advance(s,t,p,1000) == repeat[i] && s.until == t + 266667);
        assert(advance(s,t,p,5000) == 0);
        if (p <= 4167) assert(advance(s,t,p,1200) == (p == 4167 ? 50 : 0));
        uf_feedback(&s,p,t-p,t,0); // duplicate
        uf_feedback(&s,p,0,t+p,0);
        assert(s.last_feedback == t && s.late == 400);
        t += 2*p;
        uf_feedback(&s,p,t-p,t,60);
        assert(s.until == t+1000000 && s.level == 2);
        if (p <= 4167) assert(advance(s,t,p,1000) == 60);
        uf_feedback(&s,p,t+1000000,t+1000000,0);
        uf_feedback(&s,p,t+2000000,t+2000000,0);
        assert(!s.level && !s.until);
        t += 3000000;
        uf_feedback(&s,p,t-p,t,100);
        t += 2000000;
        uf_feedback(&s,p,t-p,t,100);
        assert(s.level == 1 && !s.late);
        uf_feedback(&s,p,t+1900000,t+1900000,0);
        uf_feedback(&s,p,t+2000000-p,t+2000000,100);
        assert(s.level == 1 && !s.late); // sparse feedback across the clean interval
        assert(uf_dispatch(&s,t,t+1,t+p,p,0,1000)==t);
    }
}
