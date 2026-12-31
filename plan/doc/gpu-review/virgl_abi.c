/* Host-only G7 check. Build against the two verified upstream headers. */
#include <stddef.h>
#include <stdio.h>
#include "virgl_hw.h"
#include "virgl_protocol.h"

_Static_assert(sizeof(struct virgl_caps_v1) == 308, "VirGL v1 layout");
_Static_assert(sizeof(struct virgl_caps_v2) == 1408, "VirGL v2 layout");
_Static_assert(offsetof(struct virgl_caps_v2, host_feature_check_version) == 556, "feature check");
_Static_assert(offsetof(struct virgl_caps_v2, renderer) == 696, "renderer offset");
_Static_assert(VIRGL_FORMAT_B8G8R8A8_UNORM == 1 && VIRGL_BIND_RENDER_TARGET == 2, "target");
_Static_assert(VIRGL_CCMD_DRAW_VBO == 8 && VIRGL_CCMD_SET_FRAMEBUFFER_STATE == 5, "commands");
_Static_assert(VIRGL_CMD0(VIRGL_CCMD_CLEAR, 0, VIRGL_OBJ_CLEAR_SIZE) == 0x00080007, "clear header");
_Static_assert(VIRGL_CMD0(VIRGL_CCMD_CREATE_OBJECT, 0x12, 5) == 0x00051201, "object field");

int main(void) {
    struct virgl_caps_v1 a;
    struct virgl_caps_v2 b;
    if (fread(&a, sizeof a, 1, stdin) != 1 || fread(&b, sizeof b, 1, stdin) != 1 ||
        fgetc(stdin) != EOF || ferror(stdin) || a.max_version != 1 || b.v1.max_version != 2 ||
        b.host_feature_check_version != 23) {
        fputs("unexpected VirGL capabilities\n", stderr);
        return 1;
    }
    printf("v1=%zu v2=%zu feature=%u renderer=%.64s\n", sizeof a, sizeof b,
           b.host_feature_check_version, b.renderer);
    return 0;
}
