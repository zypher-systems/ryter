// Business-day arithmetic over ISO dates ("YYYY-MM-DD"), all in UTC.

const DAY_MS = 86_400_000;
const NAMES = ["SUN", "MON", "TUE", "WED", "THU", "FRI", "SAT"];

function toTime(day: string): number {
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(day);
  if (m) {
    const [y, mo, d] = [Number(m[1]), Number(m[2]), Number(m[3])];
    const t = Date.UTC(y, mo - 1, d);
    const back = new Date(t);
    if (y >= 1 && back.getUTCFullYear() === y && back.getUTCMonth() === mo - 1 && back.getUTCDate() === d) {
      return t;
    }
  }
  throw new RangeError(`invalid day: ${day}`);
}

function toDay(t: number): string {
  return new Date(t).toISOString().slice(0, 10);
}

/** 0 for Sunday through 6 for Saturday. */
export function weekday(day: string): number {
  return new Date(toTime(day)).getUTCDay();
}

type Rule =
  | { kind: "fixed"; month: number; day: number }
  | { kind: "once"; time: number }
  | { kind: "nth"; month: number; dow: number; n: number };

function parseHoliday(text: string): Rule {
  let m = /^(\d{2})-(\d{2})$/.exec(text);
  if (m) {
    const month = Number(m[1]);
    const day = Number(m[2]);
    // Any year that has the date: 2000 is a leap year.
    const t = Date.UTC(2000, month - 1, day);
    if (month >= 1 && month <= 12 && new Date(t).getUTCDate() === day && new Date(t).getUTCMonth() === month - 1) {
      return { kind: "fixed", month, day };
    }
    throw new RangeError(`invalid holiday: ${text}`);
  }
  if (/^\d{4}-\d{2}-\d{2}$/.test(text)) {
    try {
      return { kind: "once", time: toTime(text) };
    } catch {
      throw new RangeError(`invalid holiday: ${text}`);
    }
  }
  m = /^(\d{2})\/([A-Z]{3})\/(-1|[1-5])$/.exec(text);
  if (m && Number(m[1]) >= 1 && Number(m[1]) <= 12 && NAMES.includes(m[2])) {
    return { kind: "nth", month: Number(m[1]), dow: NAMES.indexOf(m[2]), n: Number(m[3]) };
  }
  throw new RangeError(`invalid holiday: ${text}`);
}

/** The days a rule puts in `year`, as times. */
function inYear(rule: Rule, year: number): number[] {
  if (rule.kind === "once") {
    return new Date(rule.time).getUTCFullYear() === year ? [rule.time] : [];
  }
  if (rule.kind === "fixed") {
    const t = Date.UTC(year, rule.month - 1, rule.day);
    if (new Date(t).getUTCMonth() !== rule.month - 1) return []; // 02-29 in a common year
    const dow = new Date(t).getUTCDay();
    if (dow === 6) return [t - DAY_MS];
    if (dow === 0) return [t + DAY_MS];
    return [t];
  }
  const first = Date.UTC(year, rule.month - 1, 1);
  const days: number[] = [];
  for (let t = first; new Date(t).getUTCMonth() === rule.month - 1; t += DAY_MS) {
    if (new Date(t).getUTCDay() === rule.dow) days.push(t);
  }
  const pick = rule.n === -1 ? days[days.length - 1] : days[rule.n - 1];
  return pick === undefined ? [] : [pick];
}

export class Calendar {
  private rules: Rule[];
  private weekend: Set<number>;
  private years = new Map<number, Set<number>>();

  constructor(holidays: string[] = [], options: { weekend?: number[] } = {}) {
    this.rules = holidays.map(parseHoliday);
    const weekend = options.weekend ?? [0, 6];
    for (const d of weekend) {
      if (!Number.isInteger(d) || d < 0 || d > 6) throw new RangeError(`invalid weekend day: ${d}`);
    }
    this.weekend = new Set(weekend);
    if (this.weekend.size === 7) throw new RangeError("no business days in the week");
  }

  /** Observed holidays falling in `year`, whichever year's rule put them there. */
  private holidays(year: number): Set<number> {
    let set = this.years.get(year);
    if (!set) {
      set = new Set();
      for (const rule of this.rules) {
        for (const y of [year - 1, year, year + 1]) {
          for (const t of inYear(rule, y)) {
            if (new Date(t).getUTCFullYear() === year) set.add(t);
          }
        }
      }
      this.years.set(year, set);
    }
    return set;
  }

  private open(t: number): boolean {
    const d = new Date(t);
    return !this.weekend.has(d.getUTCDay()) && !this.holidays(d.getUTCFullYear()).has(t);
  }

  isBusinessDay(day: string): boolean {
    return this.open(toTime(day));
  }

  addBusinessDays(day: string, n: number): string {
    if (!Number.isInteger(n)) throw new RangeError(`invalid count: ${n}`);
    let t = toTime(day);
    if (n === 0) {
      while (!this.open(t)) t += DAY_MS;
      return toDay(t);
    }
    const step = n > 0 ? DAY_MS : -DAY_MS;
    let left = Math.abs(n);
    while (left > 0) {
      t += step;
      if (this.open(t)) left--;
    }
    return toDay(t);
  }

  businessDaysBetween(from: string, to: string): number {
    const a = toTime(from);
    const b = toTime(to);
    if (a > b) return -this.businessDaysBetween(to, from);
    let count = 0;
    for (let t = a + DAY_MS; t <= b; t += DAY_MS) {
      if (this.open(t)) count++;
    }
    return count;
  }
}
