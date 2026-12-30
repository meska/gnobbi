#include <stdint.h>
#include <stddef.h>
// C ABI of crates/gnobbi-share (search) and crates/gnobbi-nse (send), both in libgnobbi_share.a. Free every *out with gnobbi_nse_free.
// search: 0 = *out is JSON {accounts, suggest, rows:[{tag,label,account,room,name,dm,ts,conversation}]}; 1 = no room index (*out NULL).
int32_t gnobbi_share_search(const char *data_dir, const char *query, char **out);
// send: 0 = *out is JSON {event_id}, and when picture is not NULL and the chat may be suggested, *picture its PNG/JPEG (free with
// gnobbi_nse_free_bytes); else *out is NULL: 1 = bad input, 2 = network or server, 3 = account store (session missing, lock held).
int32_t gnobbi_share_send(const char *data_dir, const char *tag, const char *pass, const char *room, const char *file, const char *filename, const char *mime, const char *caption, char **out, uint8_t **picture, size_t *picture_len);
void gnobbi_nse_free_bytes(uint8_t *p, size_t len);
void gnobbi_nse_free(char *p);
uint64_t gnobbi_nse_peak_footprint(void);
