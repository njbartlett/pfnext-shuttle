// Weather forecasts for where the sessions on show are held. Each place's
// forecast is asked for once the sessions have arrived, separately from them,
// so the session list never waits on the weather; a forecast that fails to
// load just leaves its sessions without an indicator, and no error is shown.
// Sessions at the same place share a forecast, asked for through any one of
// them.
import { computed, reactive, watch, type Ref } from 'vue'
import {
  forecastPeriodAt, getSessionForecast, sessionPlace, type Forecast, type ForecastPeriod, type Session
} from '@pfnext/shared'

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
  // By sessionPlace
  const loaded = reactive(new Map<string, Loaded>())
  const loading = new Set<string>()

  function isUpcoming(session: Session, now: number): boolean {
    const time = new Date(session.datetime).getTime()
    return time >= now && time < now + FORECAST_RANGE_MILLIS
  }

  function load() {
    const now = Date.now()
    // One upcoming session at each place
    const places = new Map<string, number>()
    for (const session of sessions.value) {
      const place = sessionPlace(session)
      if (place !== null && isUpcoming(session, now) && !places.has(place)) {
        places.set(place, session.id)
      }
    }
    for (const [place, sessionId] of places) {
      const previous = loaded.get(place)
      if (loading.has(place) || (previous && now - previous.at < RELOAD_AFTER_MILLIS)) {
        continue
      }
      loading.add(place)
      getSessionForecast(sessionId)
        .then(
          (forecast) => loaded.set(place, { forecast, at: Date.now() }),
          // Keep any forecast we already have
          () => loaded.set(place, { forecast: previous?.forecast ?? null, at: Date.now() })
        )
        .finally(() => loading.delete(place))
    }
  }

  watch(sessions, load, { immediate: true })

  // The forecast for the time of an upcoming session, or null
  function periodFor(session: Session): ForecastPeriod | null {
    const place = sessionPlace(session)
    if (place === null || !isUpcoming(session, Date.now())) {
      return null
    }
    const forecast = loaded.get(place)?.forecast
    return forecast ? forecastPeriodAt(forecast, session.datetime) : null
  }

  // Whether any session on show has a forecast, and so needs the credit
  const anyShown = computed(() => sessions.value.some((session) => periodFor(session) !== null))

  return { periodFor, anyShown }
}
