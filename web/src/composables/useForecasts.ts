// Weather forecasts for the locations of the sessions on show. Each location's
// forecast is asked for once the sessions have arrived, separately from them,
// so the session list never waits on the weather; a forecast that fails to
// load just leaves its sessions without an indicator, and no error is shown.
import { computed, reactive, watch, type Ref } from 'vue'
import { forecastPeriodAt, getLocationForecast, type Forecast, type ForecastPeriod, type Session } from '@pfnext/shared'

// MET Norway's forecasts reach about nine days ahead
const FORECAST_RANGE_MILLIS = 10 * 24 * 60 * 60 * 1000
// The server refreshes a forecast no more than every few hours, so a page
// left open asks again only after this long (or, after a failure, retries)
const RELOAD_AFTER_MILLIS = 30 * 60 * 1000

interface Loaded {
  forecast: Forecast | null
  at: number
}

export function useForecasts(sessions: Ref<Session[]>) {
  const loaded = reactive(new Map<number, Loaded>())
  const loading = new Set<number>()

  function isUpcoming(session: Session, now: number): boolean {
    const time = new Date(session.datetime).getTime()
    return time >= now && time < now + FORECAST_RANGE_MILLIS
  }

  function load() {
    const now = Date.now()
    const locationIds = new Set(
      sessions.value.filter((session) => isUpcoming(session, now)).flatMap((session) => locationId(session) ?? [])
    )
    for (const id of locationIds) {
      const previous = loaded.get(id)
      if (loading.has(id) || (previous && now - previous.at < RELOAD_AFTER_MILLIS)) {
        continue
      }
      loading.add(id)
      getLocationForecast(id)
        .then(
          (forecast) => loaded.set(id, { forecast, at: Date.now() }),
          // Keep any forecast we already have
          () => loaded.set(id, { forecast: previous?.forecast ?? null, at: Date.now() })
        )
        .finally(() => loading.delete(id))
    }
  }

  watch(sessions, load, { immediate: true })

  // Forecasts are asked for by location table id, so a session whose
  // location is not (or no longer) in the table has none
  function locationId(session: Session): number | null {
    return session.location?.id ?? null
  }

  // The forecast for the time of an upcoming session, or null
  function periodFor(session: Session): ForecastPeriod | null {
    const id = locationId(session)
    if (id === null || !isUpcoming(session, Date.now())) {
      return null
    }
    const forecast = loaded.get(id)?.forecast
    return forecast ? forecastPeriodAt(forecast, session.datetime) : null
  }

  // Whether any session on show has a forecast, and so needs the credit
  const anyShown = computed(() => sessions.value.some((session) => periodFor(session) !== null))

  return { periodFor, anyShown }
}
