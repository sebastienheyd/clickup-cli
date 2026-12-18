Hello [@Jane Roe](#user_mention#987654),

The VAT amount was rounded to the euro instead of the cent.

Fix applied:
- rounding to the cent in the billing service
- new test on amounts with decimals

To check in staging on an invoice with a discount: https://app.clickup.com/t/86xyz9876

```php
$total = round($amount, 2);
```
