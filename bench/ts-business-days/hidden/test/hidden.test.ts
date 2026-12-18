import assert from "node:assert/strict";
import { test } from "node:test";

import { Calendar, weekday } from "../src/index.ts";

function failure(fn: () => unknown): string {
  try {
    fn();
  } catch (e) {
    assert.ok(e instanceof RangeError, `not a RangeError: ${e}`);
    return e.message;
  }
  assert.fail("no error");
}

test("a fixed holiday is observed across the turn of the year", () => {
  // 2022-01-01 was a Saturday: observed on Friday 2021-12-31.
  const cal = new Calendar(["01-01"]);
  assert.equal(cal.isBusinessDay("2021-12-31"), false);
  assert.equal(cal.isBusinessDay("2022-01-03"), true);
  assert.equal(cal.addBusinessDays("2021-12-30", 1), "2022-01-03");
  assert.equal(cal.businessDaysBetween("2021-12-29", "2022-01-04"), 3);
  // 2023-12-31 was a Sunday: a 12-31 holiday is observed on 2024-01-01.
  const eve = new Calendar(["12-31"]);
  assert.equal(eve.isBusinessDay("2024-01-01"), false);
  assert.equal(eve.addBusinessDays("2023-12-29", 1), "2024-01-02");
});

test("Saturday goes to Friday, Sunday to Monday, whatever the weekend", () => {
  // 2027-07-04 is a Sunday, 2026-07-04 a Saturday.
  const cal = new Calendar(["07-04"]);
  assert.equal(cal.isBusinessDay("2027-07-05"), false);
  assert.equal(cal.isBusinessDay("2026-07-03"), false);
  const sunOnly = new Calendar(["07-04"], { weekend: [0] });
  assert.equal(sunOnly.isBusinessDay("2026-07-04"), true);
  assert.equal(sunOnly.isBusinessDay("2026-07-03"), false);
});

test("one-off dates are never moved, and only count in their year", () => {
  const cal = new Calendar(["2026-07-04"]);
  assert.equal(cal.isBusinessDay("2026-07-03"), true);
  assert.equal(cal.isBusinessDay("2026-07-06"), true);
  const once = new Calendar(["2026-07-08"]);
  assert.equal(once.isBusinessDay("2026-07-08"), false);
  assert.equal(once.isBusinessDay("2027-07-08"), true);
});

test("nth weekday rules: last, and a fifth that a month may not have", () => {
  const cal = new Calendar(["05/MON/-1", "02/FRI/5", "08/MON/5"]);
  assert.equal(cal.isBusinessDay("2026-05-25"), false);
  assert.equal(cal.isBusinessDay("2026-05-18"), true);
  // February 2026 has four Fridays: no holiday that year.
  assert.equal(cal.isBusinessDay("2026-02-27"), true);
  // August 2026 has five Mondays: the 31st.
  assert.equal(cal.isBusinessDay("2026-08-31"), false);
  // A weekend day stays where it is: 11/SAT/1 is not moved.
  const sat = new Calendar(["11/SAT/1"]);
  assert.equal(sat.isBusinessDay("2026-11-06"), true);
  assert.equal(sat.isBusinessDay("2026-11-09"), true);
});

test("02-29 is a holiday only in leap years", () => {
  const cal = new Calendar(["02-29"]);
  assert.equal(cal.isBusinessDay("2028-02-29"), false);
  assert.equal(cal.isBusinessDay("2027-02-26"), true);
  assert.equal(cal.isBusinessDay("2027-03-01"), true);
});

test("adding zero rolls forward, adding a negative goes back", () => {
  const cal = new Calendar(["12-25"]);
  assert.equal(cal.addBusinessDays("2026-12-25", 0), "2026-12-28");
  assert.equal(cal.addBusinessDays("2026-12-24", 0), "2026-12-24");
  assert.equal(cal.addBusinessDays("2026-12-28", -1), "2026-12-24");
  assert.equal(cal.addBusinessDays("2026-12-27", -1), "2026-12-24");
  assert.equal(cal.addBusinessDays("2026-12-26", 1), "2026-12-28");
});

test("between counts the end and not the start, and is signed", () => {
  const cal = new Calendar();
  assert.equal(cal.businessDaysBetween("2026-12-14", "2026-12-14"), 0);
  assert.equal(cal.businessDaysBetween("2026-12-14", "2026-12-18"), 4);
  assert.equal(cal.businessDaysBetween("2026-12-18", "2026-12-14"), -4);
  assert.equal(cal.businessDaysBetween("2026-12-12", "2026-12-13"), 0);
  assert.equal(cal.businessDaysBetween("2026-12-21", "2026-12-12"), -6);
});

test("weekday of far dates", () => {
  assert.equal(weekday("1900-01-01"), 1);
  assert.equal(weekday("2200-12-31"), 3);
});

test("errors", () => {
  const cal = new Calendar();
  assert.equal(failure(() => cal.isBusinessDay("2026-02-30")), "invalid day: 2026-02-30");
  assert.equal(failure(() => cal.addBusinessDays("2026-1-05", 1)), "invalid day: 2026-1-05");
  assert.equal(failure(() => weekday("2027-02-29")), "invalid day: 2027-02-29");
  assert.equal(failure(() => cal.businessDaysBetween("2026-01-01", "tomorrow")), "invalid day: tomorrow");
  assert.equal(failure(() => cal.addBusinessDays("2026-01-05", 1.5)), "invalid count: 1.5");
  assert.equal(failure(() => new Calendar(["13-01"])), "invalid holiday: 13-01");
  assert.equal(failure(() => new Calendar(["02-30"])), "invalid holiday: 02-30");
  assert.equal(failure(() => new Calendar(["2026-02-29"])), "invalid holiday: 2026-02-29");
  assert.equal(failure(() => new Calendar(["11/THURS/4"])), "invalid holiday: 11/THURS/4");
  assert.equal(failure(() => new Calendar(["11/THU/6"])), "invalid holiday: 11/THU/6");
  assert.equal(failure(() => new Calendar(["11/THU/0"])), "invalid holiday: 11/THU/0");
  assert.equal(failure(() => new Calendar(["xmas"])), "invalid holiday: xmas");
  assert.equal(failure(() => new Calendar([], { weekend: [7] })), "invalid weekend day: 7");
  assert.equal(
    failure(() => new Calendar([], { weekend: [0, 1, 2, 3, 4, 5, 6] })),
    "no business days in the week",
  );
});
