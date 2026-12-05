// 跨语言 cron 探针（.NET 侧）：用 Cronos 0.13 输出 next times，格式与 Rust 探针一致。
// 用法：cron-probe-dotnet [--tz <Windows 时区 id>] [--from <RFC3339 UTC>] <expr>...
using System.Globalization;
using Cronos;

var tzId = "China Standard Time";
var from = "2026-12-05T11:57:31Z";
var exprs = new List<string>();

for (var i = 0; i < args.Length; i++)
{
    if (args[i] == "--tz" && i + 1 < args.Length) tzId = args[++i];
    else if (args[i] == "--from" && i + 1 < args.Length) from = args[++i];
    else exprs.Add(args[i]);
}

var zone = TimeZoneInfo.FindSystemTimeZoneById(tzId);
var start = DateTime.Parse(from, CultureInfo.InvariantCulture, DateTimeStyles.AdjustToUniversal | DateTimeStyles.AssumeUniversal);

foreach (var text in exprs)
{
    CronExpression cron;
    try
    {
        cron = CronExpression.Parse(text);
    }
    catch (Exception ex)
    {
        Console.WriteLine($"{text}\tPARSE_ERROR\t{ex.GetType().Name}: {ex.Message.Replace('\n', ' ')}");
        continue;
    }

    var cursor = start;
    for (var i = 0; i < 3; i++)
    {
        var next = cron.GetNextOccurrence(cursor, zone);
        if (next is null)
        {
            Console.WriteLine($"{text}\tNONE\t{i}");
            break;
        }
        Console.WriteLine($"{text}\t{next.Value.ToUniversalTime().ToString("yyyy-MM-dd'T'HH:mm:ss'Z'", CultureInfo.InvariantCulture)}\t{i}");
        cursor = next.Value;
    }
}
