// Runs every case in test/cases.txt and prints each one; exits 1 on a
// failure. A line of cases.txt is tab-separated: the kind (weekday, is, add
// or between), the calendar for all but weekday, the arguments, and the
// expected result last.
import { readFileSync } from "node:fs";

import { Calendar, weekday } from "../src/index.ts";

const calendars: Record<string, Calendar> = {
  us: new Calendar([
    "01-01", "01/MON/3", "05/MON/-1", "06-19", "07-04", "09/MON/1", "11/THU/4", "2026-11-27", "12-25",
  ]),
  gulf: new Calendar(["12-02", "03/SUN/5", "2026-03-20"], { weekend: [5, 6] }),
};

function run(kind: string, args: string[]): string {
  if (kind === "weekday") return String(weekday(args[0]));
  const cal = calendars[args[0]];
  if (kind === "is") return cal.isBusinessDay(args[1]) ? "yes" : "no";
  if (kind === "add") return cal.addBusinessDays(args[1], Number(args[2]));
  if (kind === "between") return String(cal.businessDaysBetween(args[1], args[2]));
  throw new Error(`unknown kind ${kind}`);
}

const lines = readFileSync(new URL("cases.txt", import.meta.url), "utf8").split("\n").filter((l) => l !== "");
let failed = 0;
lines.forEach((line, i) => {
  const fields = line.split("\t");
  const kind = fields[0];
  const expected = fields[fields.length - 1];
  const args = fields.slice(1, -1);
  const number = String(i + 1).padStart(4, "0");
  const shown = `${kind} ${args.join(" ")}`;
  let got: string;
  try {
    got = run(kind, args);
  } catch (e) {
    got = `threw ${e instanceof Error ? `${e.name}: ${e.message}` : String(e)}`;
  }
  if (got === expected) {
    console.log(`ok   ${number}  ${shown} -> ${got}`);
  } else {
    failed++;
    console.log(`FAIL ${number}  ${shown}`);
    console.log(`       expected: ${expected}`);
    console.log(`       got:      ${got}`);
  }
});
console.log(`${lines.length} cases, ${lines.length - failed} passed, ${failed} failed`);
process.exitCode = failed ? 1 : 0;
