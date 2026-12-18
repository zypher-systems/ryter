// Business-day arithmetic over ISO dates ("YYYY-MM-DD"), all in UTC.

const DAY_MS = 86_400_000;

function toTime(day: string): number {
  return Date.parse(`${day}T00:00:00Z`);
}

function toDay(t: number): string {
  return new Date(t).toISOString().slice(0, 10);
}

/** 0 for Sunday through 6 for Saturday. */
export function weekday(day: string): number {
  return new Date(toTime(day)).getUTCDay();
}

export class Calendar {
  private holidays: Set<string>;
  private weekend: Set<number>;

  /** `holidays` are "MM-DD", every year on that date. */
  constructor(holidays: string[] = [], options: { weekend?: number[] } = {}) {
    this.holidays = new Set(holidays);
    this.weekend = new Set(options.weekend ?? [0, 6]);
  }

  isBusinessDay(day: string): boolean {
    return !this.weekend.has(weekday(day)) && !this.holidays.has(day.slice(5));
  }

  /** The `n`th business day after `day`. */
  addBusinessDays(day: string, n: number): string {
    let t = toTime(day);
    let left = n;
    while (left > 0) {
      t += DAY_MS;
      if (this.isBusinessDay(toDay(t))) left--;
    }
    return toDay(t);
  }

  /** Business days from `from` to `to`. */
  businessDaysBetween(from: string, to: string): number {
    let count = 0;
    for (let t = toTime(from); t <= toTime(to); t += DAY_MS) {
      if (this.isBusinessDay(toDay(t))) count++;
    }
    return count;
  }
}
