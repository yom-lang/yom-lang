// P3.35 equivalent workloads (Go).
//
// Reads two positive decimal integers on separate lines -- a workload
// number (1..8) and N -- then prints one signed decimal answer and LF.
// Each line is an optional single leading '+', one or more ASCII digits
// with value in 1..2^63-1, and an LF or CRLF terminator; the final line
// may instead end at EOF, and no bytes may follow the second line.
// Malformed or unsupported input exits nonzero without printing an
// answer. Algorithms, inputs and expected-output formulas are fixed by
// benchmarks/workloads/README.md; this file follows that contract exactly.
package main

import (
	"errors"
	"io"
	"math"
	"os"
	"strconv"
)

func fail(message string) {
	_, _ = io.WriteString(os.Stderr, message+"\n")
	os.Exit(1)
}

// parsePositiveDecimal consumes one uniformly formatted line starting
// at *cursor: an optional single leading '+', one or more ASCII digits
// with value in 1..math.MaxInt64, then LF or CRLF. EOF terminates only
// the final line (requireLF == false). A CR is valid only immediately
// before the LF of a terminator. It returns the value and leaves
// *cursor just after the terminator (or at EOF).
func parsePositiveDecimal(data []byte, cursor *int, requireLF bool, what string) int64 {
	if *cursor < len(data) && data[*cursor] == '+' {
		*cursor++
	}
	seenDigit := false
	var value int64
	for *cursor < len(data) {
		b := data[*cursor]
		if b == '\n' {
			if !seenDigit || value <= 0 {
				fail("invalid " + what)
			}
			*cursor++
			return value
		}
		if b == '\r' {
			if !seenDigit || value <= 0 {
				fail("invalid " + what)
			}
			if *cursor+1 >= len(data) || data[*cursor+1] != '\n' {
				fail("invalid " + what)
			}
			*cursor += 2
			return value
		}
		if b < '0' || b > '9' {
			fail("invalid " + what)
		}
		seenDigit = true
		digit := int64(b - '0')
		if value > (math.MaxInt64-digit)/10 {
			fail(what + " out of range")
		}
		value = value*10 + digit
		*cursor++
	}
	if !seenDigit || value <= 0 || requireLF {
		fail("invalid " + what)
	}
	return value
}

func readInput() (int64, int64) {
	data, err := io.ReadAll(os.Stdin)
	if err != nil {
		fail("invalid input")
	}
	cursor := 0
	workload := parsePositiveDecimal(data, &cursor, true, "workload number")
	n := parsePositiveDecimal(data, &cursor, false, "N")
	if cursor != len(data) {
		fail("trailing input after second line")
	}
	if workload < 1 || workload > 8 {
		fail("unsupported workload number")
	}
	return workload, n
}

// 1. Recursive Fibonacci: fib(n) returns n for n < 2, else
// fib(n-1) + fib(n-2). No memoization.
func fib(n int64) int64 {
	if n < 2 {
		return n
	}
	return fib(n-1) + fib(n-2)
}

func fibonacciWorkload(n int64) int64 {
	return fib(n)
}

// 2. Prime sieve over a fresh zeroed 64-integer array per iteration.
func sieveWorkload(n int64) int64 {
	var answer int64
	for i := int64(0); i < n; i++ {
		var marked [64]int64
		limit := 48 + i%16
		for p := int64(2); p*p <= limit; p++ {
			if marked[p] == 0 {
				for multiple := p * p; multiple <= limit; multiple += p {
					marked[multiple] = 1
				}
			}
		}
		for value := int64(2); value <= limit; value++ {
			if marked[value] == 0 {
				answer++
			}
		}
	}
	return answer
}

// 3. Matrix multiplication of flat 4x4 arrays, row/column/k loops.
func matrixWorkload(n int64) int64 {
	var answer int64
	for i := int64(0); i < n; i++ {
		var a [16]int64
		var b [16]int64
		var c [16]int64
		for j := int64(0); j < 16; j++ {
			a[j] = (i + j) % 17
			b[j] = (i + 2*j) % 13
		}
		for row := 0; row < 4; row++ {
			for col := 0; col < 4; col++ {
				var total int64
				for k := 0; k < 4; k++ {
					total += a[row*4+k] * b[k*4+col]
				}
				c[row*4+col] = total
			}
		}
		answer += c[i%16]
	}
	return answer
}

// 4. Bubble sort: 15 full left-to-right adjacent passes over 16 entries.
func sortWorkload(n int64) int64 {
	var answer int64
	for i := int64(0); i < n; i++ {
		var a [16]int64
		for j := int64(0); j < 16; j++ {
			a[j] = (i + 17*j) % 31
		}
		for pass := 0; pass < 15; pass++ {
			for j := 0; j < 15; j++ {
				if a[j] > a[j+1] {
					a[j], a[j+1] = a[j+1], a[j]
				}
			}
		}
		answer += a[i%16]
	}
	return answer
}

// 5. String building: native concatenation, a new logical string each
// time, no pre-sizing and no builder. len(s) is the byte length.
func stringWorkload(n int64) int64 {
	var answer int64
	for i := int64(0); i < n; i++ {
		s := strconv.FormatInt(i, 10)
		for k := 0; k < 8; k++ {
			s = s + "-yom"
		}
		answer += int64(len(s))
	}
	return answer
}

// 6. Bank transfers between two accounts starting at 1000 each.
func transfer(sender int64, receiver int64, amount int64) (int64, int64) {
	if amount <= 0 {
		fail("transfer amount must be positive")
	}
	if amount > sender {
		fail("transfer amount exceeds sender balance")
	}
	newSender := sender - amount
	newReceiver := receiver + amount
	if newSender != sender-amount {
		fail("sender balance delta mismatch")
	}
	if newReceiver != receiver+amount {
		fail("receiver balance delta mismatch")
	}
	return newSender, newReceiver
}

func bankWorkload(n int64) int64 {
	first := int64(1000)
	second := int64(1000)
	var answer int64
	for i := int64(0); i < n; i++ {
		amount := i%7 + 1
		if i%2 == 0 {
			first, second = transfer(first, second, amount)
		} else {
			second, first = transfer(second, first, amount)
		}
		answer += first
	}
	return answer
}

// 7. Resource cleanup. The ticket is a mock: it holds no OS resource,
// and an optimizer may eliminate unobservable cleanup (see
// benchmarks/workloads/README.md). Each ticket is closed by a deferred
// call in the per-ticket function below.
type ticket struct {
	id     int64
	closed bool
}

func newTicket(id int64) *ticket {
	if id <= 0 {
		fail("ticket id must be positive")
	}
	return &ticket{id: id}
}

func (t *ticket) close() {
	if t.closed {
		fail("ticket already closed")
	}
	t.closed = true
	t.id = 0
}

func ticketValue(t *ticket) int64 {
	return t.id % 97
}

func runTicket(i int64) int64 {
	t := newTicket(i + 1)
	defer t.close()
	return ticketValue(t)
}

func resourceWorkload(n int64) int64 {
	var answer int64
	for i := int64(0); i < n; i++ {
		answer += runTicket(i)
	}
	return answer
}

// 8. Result propagation with an explicit value/error pair.
var errInner = errors.New("inner operation failed")

func inner(i int64) (int64, error) {
	if i%5 == 0 {
		return 0, errInner
	}
	return i % 101, nil
}

func wrapper(i int64) (int64, error) {
	value, err := inner(i)
	if err != nil {
		return 0, err
	}
	return value + 1, nil
}

func resultWorkload(n int64) int64 {
	var answer int64
	for i := int64(0); i < n; i++ {
		value, err := wrapper(i)
		if err != nil {
			answer += 3
		} else {
			answer += value
		}
	}
	return answer
}

func main() {
	workload, n := readInput()
	var answer int64
	switch workload {
	case 1:
		answer = fibonacciWorkload(n)
	case 2:
		answer = sieveWorkload(n)
	case 3:
		answer = matrixWorkload(n)
	case 4:
		answer = sortWorkload(n)
	case 5:
		answer = stringWorkload(n)
	case 6:
		answer = bankWorkload(n)
	case 7:
		answer = resourceWorkload(n)
	case 8:
		answer = resultWorkload(n)
	default:
		fail("unsupported workload number")
	}
	// Write bytes so stdout is LF-terminated as specified.
	_, _ = io.WriteString(os.Stdout, strconv.FormatInt(answer, 10)+"\n")
}
