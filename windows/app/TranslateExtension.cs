using System;
using System.Globalization;
using System.Windows;
using System.Windows.Markup;

namespace Selo;

public sealed class TranslateExtension(string key) : MarkupExtension
{
    public static FlowDirection Direction => CultureInfo.CurrentUICulture.TextInfo.IsRightToLeft
        ? FlowDirection.RightToLeft : FlowDirection.LeftToRight;

    public override object ProvideValue(IServiceProvider provider) => Strings.Tr(key);
}
