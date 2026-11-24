#include <stdint.h>
// C ABI of crates/gnobbi-nse (share.rs). send: 0 = *out is JSON {event_id}; 1 = failure, *out is NULL. Free *out with gnobbi_nse_free.
int32_t gnobbi_share_send(const char *data_dir, const char *tag, const char *pass, const char *room, const char *file, const char *filename, const char *mime, const char *caption, char **out);
void gnobbi_nse_free(char *p);
uint64_t gnobbi_nse_peak_footprint(void);
