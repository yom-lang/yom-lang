#![forbid(unsafe_code)]

use std::io::{self, Read, Write};
use std::process::ExitCode;

fn fib(n: i64) -> Option<i64> {
    if n < 0 {
        return None;
    }
    if n < 2 {
        return Some(n);
    }
    let left = fib(n - 1)?;
    let right = fib(n - 2)?;
    left.checked_add(right)
}

fn workload_fib(n: i64) -> Option<i64> {
    fib(n)
}

fn workload_sieve(n: i64) -> Option<i64> {
    let mut total: i64 = 0;
    for i in 0..n {
        let mut marked = [0i64; 64];
        let limit = 48 + (i % 16);
        let mut p: i64 = 2;
        while p * p <= limit {
            if marked[p as usize] == 0 {
                let mut multiple = p * p;
                while multiple <= limit {
                    marked[multiple as usize] = 1;
                    multiple += p;
                }
            }
            p += 1;
        }
        let mut count: i64 = 0;
        for k in 2..=limit {
            if marked[k as usize] == 0 {
                count += 1;
            }
        }
        total = total.checked_add(count)?;
    }
    Some(total)
}

fn workload_matrix(n: i64) -> Option<i64> {
    let mut total: i64 = 0;
    for i in 0..n {
        let mut a = [0i64; 16];
        let mut b = [0i64; 16];
        let mut c = [0i64; 16];
        // i is positive: reducing modulo first is equivalent to
        // (i + j) % 17 and (i + 2*j) % 13, without overflow.
        let a_base = i % 17;
        let b_base = i % 13;
        for j in 0..16i64 {
            a[j as usize] = (a_base + j) % 17;
            b[j as usize] = (b_base + (2 * j)) % 13;
        }
        for row in 0..4i64 {
            for column in 0..4i64 {
                let mut sum: i64 = 0;
                for k in 0..4i64 {
                    let product =
                        a[(row * 4 + k) as usize] * b[(k * 4 + column) as usize];
                    sum = sum.checked_add(product)?;
                }
                c[(row * 4 + column) as usize] = sum;
            }
        }
        total = total.checked_add(c[(i % 16) as usize])?;
    }
    Some(total)
}

fn workload_bubble(n: i64) -> Option<i64> {
    let mut total: i64 = 0;
    for i in 0..n {
        let mut a = [0i64; 16];
        // i is positive: reducing modulo first is equivalent to
        // (i + 17*j) % 31, without overflow.
        let base = i % 31;
        for j in 0..16i64 {
            a[j as usize] = (base + (17 * j)) % 31;
        }
        for _pass in 0..15i64 {
            for j in 0..15usize {
                if a[j] > a[j + 1] {
                    a.swap(j, j + 1);
                }
            }
        }
        total = total.checked_add(a[(i % 16) as usize])?;
    }
    Some(total)
}

fn workload_string(n: i64) -> Option<i64> {
    let mut total: i64 = 0;
    for i in 0..n {
        // Native string concatenation: each step creates a new logical
        // string. No pre-sizing and no builder are used.
        let mut text = i.to_string();
        for _ in 0..8 {
            text = text + "-yom";
        }
        let length = i64::try_from(text.len()).ok()?;
        total = total.checked_add(length)?;
    }
    Some(total)
}

fn transfer(from: &mut i64, to: &mut i64, amount: i64) -> bool {
    if amount <= 0 || *from < amount {
        return false;
    }
    let old_from = *from;
    let old_to = *to;
    let expected_from = match old_from.checked_sub(amount) {
        Some(value) => value,
        None => return false,
    };
    let expected_to = match old_to.checked_add(amount) {
        Some(value) => value,
        None => return false,
    };
    *from = expected_from;
    *to = expected_to;
    *from == expected_from && *to == expected_to
}

fn workload_bank(n: i64) -> Option<i64> {
    let mut total: i64 = 0;
    let mut first: i64 = 1000;
    let mut second: i64 = 1000;
    for i in 0..n {
        let amount = (i % 7) + 1;
        let moved = if i % 2 == 0 {
            transfer(&mut first, &mut second, amount)
        } else {
            transfer(&mut second, &mut first, amount)
        };
        if !moved {
            return None;
        }
        total = total.checked_add(first)?;
    }
    Some(total)
}

struct Ticket {
    id: i64,
}

impl Ticket {
    fn new(id: i64) -> Option<Self> {
        if id <= 0 {
            None
        } else {
            Some(Self { id })
        }
    }

    fn close(&mut self) {
        self.id = 0;
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        self.close();
    }
}

fn ticket_value(ticket: &Ticket) -> i64 {
    ticket.id % 97
}

fn workload_resource(n: i64) -> Option<i64> {
    let mut total: i64 = 0;
    for i in 0..n {
        let id = i.checked_add(1)?;
        // The ticket is dropped (and therefore closed) at the end of
        // this scope, before the next iteration. There are no real OS
        // resources; an optimizer may eliminate this unobservable
        // cleanup.
        let value = {
            let ticket = Ticket::new(id)?;
            ticket_value(&ticket)
        };
        total = total.checked_add(value)?;
    }
    Some(total)
}

enum PropagationError {
    Failed,
}

fn inner_operation(i: i64) -> Result<i64, PropagationError> {
    if i % 5 == 0 {
        Err(PropagationError::Failed)
    } else {
        Ok(i % 101)
    }
}

fn wrapper_operation(i: i64) -> Result<i64, PropagationError> {
    let value = inner_operation(i)?;
    Ok(value + 1)
}

fn workload_result(n: i64) -> Option<i64> {
    let mut total: i64 = 0;
    for i in 0..n {
        let contribution = match wrapper_operation(i) {
            Ok(value) => value,
            Err(PropagationError::Failed) => 3,
        };
        total = total.checked_add(contribution)?;
    }
    Some(total)
}

fn parse_positive(data: &[u8], cursor: &mut usize, require_lf: bool) -> Option<i64> {
    // Uniform grammar: an optional single leading '+', one or more
    // ASCII digits with value in 1..=i64::MAX, then LF or CRLF. EOF
    // terminates only the final line (require_lf == false). A CR is
    // valid only immediately before the LF of a terminator.
    if *cursor < data.len() && data[*cursor] == b'+' {
        *cursor += 1;
    }
    let mut seen_digit = false;
    let mut value: i64 = 0;
    while *cursor < data.len() {
        let byte = data[*cursor];
        if byte == b'\n' {
            if !seen_digit || value <= 0 {
                return None;
            }
            *cursor += 1;
            return Some(value);
        }
        if byte == b'\r' {
            if !seen_digit || value <= 0 {
                return None;
            }
            if *cursor + 1 >= data.len() || data[*cursor + 1] != b'\n' {
                return None;
            }
            *cursor += 2;
            return Some(value);
        }
        if !byte.is_ascii_digit() {
            return None;
        }
        seen_digit = true;
        let digit = i64::from(byte - b'0');
        value = value.checked_mul(10)?.checked_add(digit)?;
        *cursor += 1;
    }
    if !seen_digit || value <= 0 || require_lf {
        None
    } else {
        Some(value)
    }
}

fn parse_inputs(data: &[u8]) -> Option<(i64, i64)> {
    let mut cursor: usize = 0;
    let workload = parse_positive(data, &mut cursor, true)?;
    let n = parse_positive(data, &mut cursor, false)?;
    if cursor != data.len() {
        return None;
    }
    if !(1..=8).contains(&workload) {
        return None;
    }
    Some((workload, n))
}

fn run_workload(workload: i64, n: i64) -> Option<i64> {
    match workload {
        1 => workload_fib(n),
        2 => workload_sieve(n),
        3 => workload_matrix(n),
        4 => workload_bubble(n),
        5 => workload_string(n),
        6 => workload_bank(n),
        7 => workload_resource(n),
        8 => workload_result(n),
        _ => None,
    }
}

fn main() -> ExitCode {
    let mut input = Vec::new();
    if io::stdin().lock().read_to_end(&mut input).is_err() {
        return ExitCode::FAILURE;
    }
    let Some((workload, n)) = parse_inputs(&input) else {
        return ExitCode::FAILURE;
    };
    let Some(answer) = run_workload(workload, n) else {
        return ExitCode::FAILURE;
    };
    let text = format!("{answer}\n");
    let mut stdout = io::stdout().lock();
    if stdout.write_all(text.as_bytes()).is_err() {
        return ExitCode::FAILURE;
    }
    if stdout.flush().is_err() {
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
