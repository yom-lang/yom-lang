#include <inttypes.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#ifdef _WIN32
#include <fcntl.h>
#include <io.h>
#endif

static bool add_checked(int64_t left, int64_t right, int64_t *out)
{
    if (out == NULL) {
        return false;
    }
    if (right > 0 && left > INT64_MAX - right) {
        return false;
    }
    if (right < 0 && left < INT64_MIN - right) {
        return false;
    }
    *out = left + right;
    return true;
}

static bool fib_rec(int64_t n, int64_t *out)
{
    if (out == NULL || n < 0) {
        return false;
    }
    if (n < 2) {
        *out = n;
        return true;
    }
    int64_t left = 0;
    int64_t right = 0;
    if (!fib_rec(n - 1, &left)) {
        return false;
    }
    if (!fib_rec(n - 2, &right)) {
        return false;
    }
    return add_checked(left, right, out);
}

static bool workload_fib(int64_t n, int64_t *answer)
{
    if (answer == NULL) {
        return false;
    }
    return fib_rec(n, answer);
}

static bool workload_sieve(int64_t n, int64_t *answer)
{
    if (answer == NULL) {
        return false;
    }
    int64_t total = 0;
    for (int64_t i = 0; i < n; ++i) {
        int64_t marked[64];
        for (int64_t j = 0; j < 64; ++j) {
            marked[j] = 0;
        }
        int64_t limit = 48 + (i % 16);
        int64_t p = 2;
        while (p * p <= limit) {
            if (marked[p] == 0) {
                int64_t multiple = p * p;
                while (multiple <= limit) {
                    marked[multiple] = 1;
                    multiple += p;
                }
            }
            ++p;
        }
        int64_t count = 0;
        for (int64_t k = 2; k <= limit; ++k) {
            if (marked[k] == 0) {
                ++count;
            }
        }
        if (!add_checked(total, count, &total)) {
            return false;
        }
    }
    *answer = total;
    return true;
}

static bool workload_matrix(int64_t n, int64_t *answer)
{
    if (answer == NULL) {
        return false;
    }
    int64_t total = 0;
    for (int64_t i = 0; i < n; ++i) {
        int64_t a[16];
        int64_t b[16];
        int64_t c[16];
        /* i is positive: reducing modulo first is equivalent to
         * (i + j) % 17 and (i + 2*j) % 13, without overflow. */
        int64_t a_base = i % 17;
        int64_t b_base = i % 13;
        for (int64_t j = 0; j < 16; ++j) {
            a[j] = (a_base + j) % 17;
            b[j] = (b_base + (2 * j)) % 13;
            c[j] = 0;
        }
        for (int64_t row = 0; row < 4; ++row) {
            for (int64_t column = 0; column < 4; ++column) {
                int64_t sum = 0;
                for (int64_t k = 0; k < 4; ++k) {
                    int64_t product = a[(row * 4) + k] * b[(k * 4) + column];
                    if (!add_checked(sum, product, &sum)) {
                        return false;
                    }
                }
                c[(row * 4) + column] = sum;
            }
        }
        if (!add_checked(total, c[i % 16], &total)) {
            return false;
        }
    }
    *answer = total;
    return true;
}

static bool workload_bubble(int64_t n, int64_t *answer)
{
    if (answer == NULL) {
        return false;
    }
    int64_t total = 0;
    for (int64_t i = 0; i < n; ++i) {
        int64_t a[16];
        /* i is positive: reducing modulo first is equivalent to
         * (i + 17*j) % 31, without overflow. */
        int64_t base = i % 31;
        for (int64_t j = 0; j < 16; ++j) {
            a[j] = (base + (17 * j)) % 31;
        }
        for (int64_t pass = 0; pass < 15; ++pass) {
            for (int64_t j = 0; j < 15; ++j) {
                if (a[j] > a[j + 1]) {
                    int64_t temporary = a[j];
                    a[j] = a[j + 1];
                    a[j + 1] = temporary;
                }
            }
        }
        if (!add_checked(total, a[i % 16], &total)) {
            return false;
        }
    }
    *answer = total;
    return true;
}

static char *append_yom(const char *text)
{
    if (text == NULL) {
        return NULL;
    }
    size_t length = strlen(text);
    if (length > SIZE_MAX - 5) {
        return NULL;
    }
    char *result = (char *)malloc(length + 5);
    if (result == NULL) {
        return NULL;
    }
    memcpy(result, text, length);
    memcpy(result + length, "-yom", 4);
    result[length + 4] = '\0';
    return result;
}

static bool workload_string(int64_t n, int64_t *answer)
{
    if (answer == NULL) {
        return false;
    }
    int64_t total = 0;
    for (int64_t i = 0; i < n; ++i) {
        char initial[32];
        int written = snprintf(initial, sizeof(initial), "%" PRId64, i);
        if (written < 0 || (size_t)written >= sizeof(initial)) {
            return false;
        }
        char *text = append_yom(initial);
        if (text == NULL) {
            return false;
        }
        for (int count = 0; count < 7; ++count) {
            char *next = append_yom(text);
            free(text);
            if (next == NULL) {
                return false;
            }
            text = next;
        }
        int64_t length = (int64_t)strlen(text);
        free(text);
        if (!add_checked(total, length, &total)) {
            return false;
        }
    }
    *answer = total;
    return true;
}

static bool transfer(int64_t *from, int64_t *to, int64_t amount)
{
    if (from == NULL || to == NULL || from == to) {
        return false;
    }
    if (amount <= 0 || *from < amount) {
        return false;
    }
    if (*to > INT64_MAX - amount) {
        return false;
    }
    int64_t old_from = *from;
    int64_t old_to = *to;
    *from -= amount;
    *to += amount;
    if (*from != old_from - amount || *to != old_to + amount) {
        return false;
    }
    return true;
}

static bool workload_bank(int64_t n, int64_t *answer)
{
    if (answer == NULL) {
        return false;
    }
    int64_t total = 0;
    int64_t first = 1000;
    int64_t second = 1000;
    for (int64_t i = 0; i < n; ++i) {
        int64_t amount = (i % 7) + 1;
        bool moved;
        if (i % 2 == 0) {
            moved = transfer(&first, &second, amount);
        } else {
            moved = transfer(&second, &first, amount);
        }
        if (!moved) {
            return false;
        }
        if (!add_checked(total, first, &total)) {
            return false;
        }
    }
    *answer = total;
    return true;
}

typedef struct {
    int64_t id;
} Ticket;

static bool ticket_new(Ticket *ticket, int64_t id)
{
    if (ticket == NULL || id <= 0) {
        return false;
    }
    ticket->id = id;
    return true;
}

static int64_t ticket_value(const Ticket *ticket)
{
    return ticket->id % 97;
}

static void ticket_close(Ticket *ticket)
{
    ticket->id = 0;
}

static bool workload_resource(int64_t n, int64_t *answer)
{
    if (answer == NULL) {
        return false;
    }
    int64_t total = 0;
    for (int64_t i = 0; i < n; ++i) {
        int64_t id = 0;
        if (!add_checked(i, 1, &id)) {
            return false;
        }
        Ticket ticket;
        if (!ticket_new(&ticket, id)) {
            return false;
        }
        int64_t value = ticket_value(&ticket);
        /* Explicit cleanup, once, before the next iteration.  There are
         * no real OS resources; an optimizer may eliminate this
         * unobservable cleanup. */
        ticket_close(&ticket);
        if (!add_checked(total, value, &total)) {
            return false;
        }
    }
    *answer = total;
    return true;
}

typedef enum {
    RESULT_OK = 0,
    RESULT_ERROR
} ResultTag;

typedef struct {
    ResultTag tag;
    int64_t value;
} Result;

static Result inner_operation(int64_t i)
{
    Result result;
    if (i % 5 == 0) {
        result.tag = RESULT_ERROR;
        result.value = 0;
    } else {
        result.tag = RESULT_OK;
        result.value = i % 101;
    }
    return result;
}

static Result wrapper_operation(int64_t i)
{
    Result inner = inner_operation(i);
    Result result;
    if (inner.tag == RESULT_ERROR) {
        return inner;
    }
    result.tag = RESULT_OK;
    if (!add_checked(inner.value, 1, &result.value)) {
        result.tag = RESULT_ERROR;
        result.value = 0;
    }
    return result;
}

static bool workload_result(int64_t n, int64_t *answer)
{
    if (answer == NULL) {
        return false;
    }
    int64_t total = 0;
    for (int64_t i = 0; i < n; ++i) {
        Result result = wrapper_operation(i);
        int64_t contribution;
        if (result.tag == RESULT_ERROR) {
            contribution = 3;
        } else {
            contribution = result.value;
        }
        if (!add_checked(total, contribution, &total)) {
            return false;
        }
    }
    *answer = total;
    return true;
}

static bool read_positive(int64_t *out, bool require_lf)
{
    if (out == NULL) {
        return false;
    }
    /* Uniform grammar: an optional single leading '+', one or more
     * ASCII digits with value in 1..INT64_MAX, then LF or CRLF. EOF
     * terminates only the final line (require_lf == false). A CR is
     * valid only immediately before the LF of a terminator. */
    int c = fgetc(stdin);
    if (c == '+') {
        c = fgetc(stdin);
    }
    bool seen_digit = false;
    int64_t value = 0;
    for (;;) {
        if (c == EOF) {
            if (!seen_digit || value <= 0 || require_lf) {
                return false;
            }
            *out = value;
            return true;
        }
        if (c == '\n') {
            if (!seen_digit || value <= 0) {
                return false;
            }
            *out = value;
            return true;
        }
        if (c == '\r') {
            if (!seen_digit || value <= 0 || fgetc(stdin) != '\n') {
                return false;
            }
            *out = value;
            return true;
        }
        if (c < '0' || c > '9') {
            return false;
        }
        seen_digit = true;
        int64_t digit = (int64_t)(c - '0');
        if (value > (INT64_MAX - digit) / 10) {
            return false;
        }
        value = (value * 10) + digit;
        c = fgetc(stdin);
    }
}

static bool read_inputs(int64_t *workload_out, int64_t *n_out)
{
    if (workload_out == NULL || n_out == NULL) {
        return false;
    }
    int64_t workload = 0;
    int64_t n = 0;
    if (!read_positive(&workload, true)) {
        return false;
    }
    if (!read_positive(&n, false)) {
        return false;
    }
    if (fgetc(stdin) != EOF) {
        return false;
    }
    if (workload < 1 || workload > 8) {
        return false;
    }
    *workload_out = workload;
    *n_out = n;
    return true;
}

int main(void)
{
#ifdef _WIN32
    if (_setmode(_fileno(stdin), _O_BINARY) == -1) {
        return 1;
    }
    if (_setmode(_fileno(stdout), _O_BINARY) == -1) {
        return 1;
    }
#endif
    int64_t workload = 0;
    int64_t n = 0;
    int64_t answer = 0;
    if (!read_inputs(&workload, &n)) {
        return 1;
    }
    bool ok = false;
    if (workload == 1) {
        ok = workload_fib(n, &answer);
    } else if (workload == 2) {
        ok = workload_sieve(n, &answer);
    } else if (workload == 3) {
        ok = workload_matrix(n, &answer);
    } else if (workload == 4) {
        ok = workload_bubble(n, &answer);
    } else if (workload == 5) {
        ok = workload_string(n, &answer);
    } else if (workload == 6) {
        ok = workload_bank(n, &answer);
    } else if (workload == 7) {
        ok = workload_resource(n, &answer);
    } else if (workload == 8) {
        ok = workload_result(n, &answer);
    }
    if (!ok) {
        return 1;
    }
    if (fprintf(stdout, "%" PRId64 "\n", answer) < 0) {
        return 1;
    }
    if (fflush(stdout) != 0) {
        return 1;
    }
    return 0;
}
