#ifndef YOM_BYTECOUNT_H
#define YOM_BYTECOUNT_H

#include <stdint.h>

/*
 * NI-01 standalone bytecount ABI (fixture only, not a public stable ABI).
 *
 * data: borrowed only for the duration of the call. NULL is checked
 * according to the table below. Non-null data at positive length covers len
 * readable bytes. Providers never dereference data, construct a slice
 * from it, or retain it.
 *
 * len: the byte length to count (returned verbatim as the count).
 *
 * out: borrowed only for the duration of the call. A null out returns
 * status 1 and writes nothing; this is checked first. A non-null out
 * must be aligned to 8 bytes, writable for one uint64_t, and disjoint
 * from [data, data + len). Providers never read *out or retain it.
 *
 * Status table:
 *   out == NULL                       -> 1, no write
 *   out != NULL, data == NULL, len>0  -> 1, no write (sentinel preserved)
 *   out != NULL, data == NULL, len==0 -> 0, writes 0
 *   out != NULL, data != NULL         -> 0, writes len (including zero)
 *
 * Alignment, lifetime, access and disjointness violations by the caller
 * are outside this ABI and are never status-1 test cases. Null handling
 * is status-only and never panics.
 */
int32_t yom_bytecount_v1_count(const uint8_t *data, uint64_t len, uint64_t *out);

#endif /* YOM_BYTECOUNT_H */
