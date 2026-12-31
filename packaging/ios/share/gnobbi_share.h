#include <stdint.h>
#include <stddef.h>
// C ABI of crates/gnobbi-share (search) and crates/gnobbi-nse (send), both in libgnobbi_share.a. Free every *out with gnobbi_nse_free.
// search: 0 = *out is JSON {accounts, suggest, rows:[{tag,label,account,room,name,dm,ts,conversation,avatar,account_avatar}]}; 1 = no room index (*out NULL).
int32_t gnobbi_share_search(const char *data_dir, const char *query, char **out);
// A share that went out, for the order of the picker (ids and counts only).
void gnobbi_share_record(const char *data_dir, const char *tag, const char *room);
// PNG of a row's "avatar", opened with the account's Keychain passphrase: 0 = *out (free with gnobbi_nse_free_bytes), 1 = none.
int32_t gnobbi_share_avatar(const char *data_dir, const char *secret, const char *file, uint8_t **out, size_t *len);
// send: 0 = *out is JSON {event_id}, and when picture is not NULL and the chat may be suggested, *picture its PNG/JPEG (free with
// gnobbi_nse_free_bytes); else *out is NULL: 1 = bad input, 2 = network or server, 3 = account store (session missing, lock held).
int32_t gnobbi_share_send(const char *data_dir, const char *tag, const char *pass, const char *room, const char *file, const char *filename, const char *mime, const char *caption, char **out, uint8_t **picture, size_t *picture_len);
void gnobbi_nse_free_bytes(uint8_t *p, size_t len);
void gnobbi_nse_free(char *p);
uint64_t gnobbi_nse_peak_footprint(void);
