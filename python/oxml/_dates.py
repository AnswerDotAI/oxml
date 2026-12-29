"Marshal and format Python datetimes for WordprocessingML reviews, comments, and properties."
from datetime import datetime, timezone

def _aware(date):
    if not isinstance(date, datetime) or date.tzinfo is None or date.utcoffset() is None:
        raise ValueError('date requires a timezone-aware datetime')
    return date

def lexical(date): return None if date is None else _aware(date).isoformat()

def utc_timestamp(date=None):
    date = datetime.now(timezone.utc) if date is None else _aware(date).astimezone(timezone.utc)
    return date.isoformat().replace('+00:00', 'Z')
