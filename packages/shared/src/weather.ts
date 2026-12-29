// Weather forecasts for session locations (backend src/weather.rs), from MET
// Norway. Forecasts reach about nine days ahead, hourly for the first two or
// three days and six-hourly after that.
import { apiRequest } from './api'
import type { Forecast, ForecastPeriod, Session } from './types'

// MET's data is licensed CC BY 4.0, which asks for this credit wherever it is
// shown
export const WEATHER_CREDIT = {
  name: 'MET Norway',
  url: 'https://www.met.no/en',
  licenceName: 'CC BY 4.0',
  licenceUrl: 'https://creativecommons.org/licenses/by/4.0/'
}

// The forecast for where a session is held. Sessions at the same place
// (sessionPlace) get the same forecast. Rejects with an ApiError: 404 for a
// session whose location has no coordinates, 503 when there is no forecast to
// be had
export async function getSessionForecast(sessionId: number): Promise<Forecast> {
  return apiRequest<Forecast>(`/sessions/${sessionId}/forecast`)
}

// A key for where a session is held, the same for every session at the same
// coordinates (to MET Norway's precision of four decimal places), or null if
// its location has none
export function sessionPlace(session: Session): string | null {
  const location = session.location
  if (location?.latitude == null || location.longitude == null) {
    return null
  }
  return `${location.latitude.toFixed(4)},${location.longitude.toFixed(4)}`
}

// The forecast period that `datetime` falls in, or null if it is outside the
// forecast
export function forecastPeriodAt(forecast: Forecast, datetime: string | Date): ForecastPeriod | null {
  const time = new Date(datetime).getTime()
  return (
    forecast.periods.find((period) => {
      const start = new Date(period.start).getTime()
      return start <= time && time < start + period.hours * 60 * 60 * 1000
    }) ?? null
  )
}

export interface WeatherSymbol {
  // A Bootstrap Icons class, e.g. "bi-cloud-rain"
  icon: string
  // e.g. "Light rain showers"
  label: string
}

// A Bootstrap icon and a description for one of MET's symbol codes, e.g.
// "lightrainshowers_day" or "heavysnowandthunder"
// (https://api.met.no/weatherapi/weathericon/2.0/documentation)
export function weatherSymbol(symbolCode: string): WeatherSymbol {
  const [base, variant] = symbolCode.split('_')
  const night = variant === 'night' || variant === 'polartwilight'
  switch (base) {
    case 'clearsky':
      return { icon: night ? 'bi-moon-stars' : 'bi-sun', label: 'Clear sky' }
    case 'fair':
      return { icon: night ? 'bi-moon' : 'bi-sun', label: 'Fair' }
    case 'partlycloudy':
      return { icon: night ? 'bi-cloud-moon' : 'bi-cloud-sun', label: 'Partly cloudy' }
    case 'cloudy':
      return { icon: 'bi-clouds', label: 'Cloudy' }
    case 'fog':
      return { icon: 'bi-cloud-fog2', label: 'Fog' }
  }

  // Precipitation: [light|heavy](rain|sleet|snow)[showers][andthunder]
  const match = /^(light|heavy)?(rain|sleet|snow)(showers)?(andthunder)?$/.exec(base)
  if (!match) {
    return { icon: 'bi-cloud', label: base }
  }
  const [, intensity, kind, showers, thunder] = match
  const words = [intensity, kind, showers ? 'showers' : null, thunder ? 'and thunder' : null].filter(Boolean).join(' ')
  const label = words.charAt(0).toUpperCase() + words.slice(1)
  let icon: string
  if (thunder) {
    icon = 'bi-cloud-lightning-rain'
  } else if (kind === 'snow') {
    icon = 'bi-cloud-snow'
  } else if (kind === 'sleet') {
    icon = 'bi-cloud-sleet'
  } else if (intensity === 'heavy') {
    icon = 'bi-cloud-rain-heavy'
  } else if (intensity === 'light') {
    icon = 'bi-cloud-drizzle'
  } else {
    icon = 'bi-cloud-rain'
  }
  return { icon, label }
}

// e.g. "7°C", rounded to a whole degree; "-0" shows as "0"
export function displayTemperature(celsius: number): string {
  return `${Math.round(celsius) || 0}°C`
}
