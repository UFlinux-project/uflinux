// SPDX-License-Identifier: GPL-3.0-only
#include <assert.h>
#include "mouse.h"

int main(void)
{
    // G502 motion and auxiliary keyboard/horizontal wheel interfaces.
    UfMouseNode main = { uf_motion_rank("1943", "0", TRUE, FALSE), "usb1", "A", "1:1.0", "event3" };
    UfMouseNode keys = { uf_motion_rank("1040", "100000000", FALSE, TRUE), "usb1", "A", "1:1.1", "event4" };
    assert(!keys.rank && main.rank);
    assert(uf_same_mouse(main, keys));
    assert(uf_prefer_mouse(main, keys) && !uf_prefer_mouse(keys, main));

    // Two full pointer interfaces, with discovery order reversed.
    UfMouseNode second = main;
    second.path = "1:1.1";
    second.node = "event1";
    assert(uf_prefer_mouse(main, second) && !uf_prefer_mouse(second, main));

    // Identical devices on a shared hub and separate mice on a receiver.
    second.usb = "usb2";
    assert(!uf_same_mouse(main, second));
    main.uniq = second.uniq = NULL;
    assert(!uf_same_mouse(main, second));
    second.usb = "usb1";
    main.uniq = "A";
    second.uniq = "B";
    assert(!uf_same_mouse(main, second));

    assert(uf_motion_rank("3", "0", TRUE, TRUE));
    assert(uf_motion_rank("0", "3", FALSE, FALSE));
    assert(uf_motion_rank(NULL, NULL, FALSE, FALSE));
    assert(!uf_motion_rank(NULL, NULL, FALSE, TRUE));
    assert(uf_xy("100 00000003") && !uf_xy("3 00000000"));
    return 0;
}
